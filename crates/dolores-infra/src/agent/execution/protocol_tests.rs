//! Exercise the production runner and Rig codec against scripted HTTP/SSE.
use super::*;
use crate::{
    database::model::ConversationData,
    model::{ModelCapabilities, create_completion_model, tools::SearchMode},
    storage::SessionStore,
    tools::{
        Invocation, ProviderCapability, Tool, ToolMetadata, ToolOutput, ToolRuntimeOwner,
        ToolSchema,
    },
};
use axum::{Json, Router, extract::State, response::IntoResponse, routing::post};
use std::{
    collections::VecDeque,
    sync::atomic::{AtomicUsize, Ordering},
};
use tokio::{
    net::TcpListener,
    task::JoinHandle,
    time::{Duration, Instant},
};

async fn canonical_rows(agent: &ExecutionAgent) -> Vec<ConversationData> {
    let store = agent.scope().session().unwrap();
    let mut rows = ConversationData::get_epoch(store.read_pool(), None)
        .await
        .unwrap();
    for row in &mut rows {
        let record = crate::storage::conversation::records::load_record_on(
            &mut *store.read_pool().acquire().await.unwrap(),
            &row.message_id,
        )
        .await
        .unwrap();
        row.message = record.message;
        row.ext_data = Some(record.metadata);
    }
    rows
}

#[derive(Default)]
struct Script {
    replies: parking_lot::Mutex<VecDeque<String>>,
    requests: parking_lot::Mutex<Vec<Value>>,
}
struct Provider {
    url: String,
    script: Arc<Script>,
    task: JoinHandle<()>,
}
impl Provider {
    async fn start(replies: Vec<Vec<Value>>) -> Self {
        let script = Arc::new(Script::default());
        script
            .replies
            .lock()
            .extend(replies.into_iter().map(|events| {
                events
                    .iter()
                    .map(|event| match event["type"].as_str() {
                        Some(kind) => format!("event: {kind}\ndata: {event}\n\n"),
                        None => format!("data: {event}\n\n"),
                    })
                    .collect::<String>()
            }));
        async fn reply(
            State(script): State<Arc<Script>>,
            Json(request): Json<Value>,
        ) -> impl IntoResponse {
            script.requests.lock().push(request);
            let body = script
                .replies
                .lock()
                .pop_front()
                .expect("unexpected retry or continuation");
            ([("content-type", "text/event-stream")], body)
        }
        let app = Router::new()
            .route("/v1/responses", post(reply))
            .route("/v1/messages", post(reply))
            .route("/v1/chat/completions", post(reply))
            .with_state(script.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Self { url, script, task }
    }
}
impl Drop for Provider {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn search() -> Arc<Tool> {
    Arc::new(Tool::provider(
        ToolMetadata::new(
            ToolSchema {
                name: "provider_web_search".into(),
                description: "Search".into(),
                parameters: json!({}),
                strict: None,
            },
            "provider",
        ),
        ProviderCapability::WebSearch { options: json!({}) },
    ))
}
async fn agent(
    protocol: ApiProtocol,
    provider: &Provider,
    tools: Vec<Arc<Tool>>,
    mode: SearchMode,
) -> (tempfile::TempDir, ExecutionAgent, ToolRuntimeOwner) {
    let mut capabilities = ModelCapabilities::default();
    capabilities.web_search = mode;
    agent_with_capabilities(protocol, provider, tools, capabilities).await
}
async fn agent_with_capabilities(
    protocol: ApiProtocol,
    provider: &Provider,
    tools: Vec<Arc<Tool>>,
    capabilities: ModelCapabilities,
) -> (tempfile::TempDir, ExecutionAgent, ToolRuntimeOwner) {
    let temp = tempfile::tempdir().unwrap();
    let session = SessionStore::open("test-session".into(), temp.path(), None)
        .await
        .unwrap();
    let pool = session.conversation_pool().clone();
    sqlx::query("CREATE TABLE sessions (id TEXT PRIMARY KEY, latest_usage_json TEXT)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO sessions(id) VALUES ('test-session')")
        .execute(&pool)
        .await
        .unwrap();
    let scope = Scope::root(session.clone(), tools).unwrap();
    let owner = ToolRuntimeOwner::new(scope.domain.clone());
    let context = crate::context::render_system("Test system", "Test", &[], temp.path());
    let mut model =
        create_completion_model(protocol, &provider.url, "fixture-key", "fixture-model").unwrap();
    // Only the fixture transport is local; compile capabilities with an official identity.
    model.base_url = match protocol {
        ApiProtocol::AnthropicMessages => "https://api.anthropic.com/v1",
        _ => "https://api.openai.com/v1",
    }
    .into();
    let profile = ModelProfile::new(
        "fixture-model".into(),
        capabilities,
        Some(4096),
        Some(1024),
        4,
        0.0,
        3,
        json!({}),
    )
    .unwrap();
    let agent = ExecutionAgent::new(
        session.session_id().into(),
        context,
        model,
        ExecutionAgentServices {
            runtime: dolores_core::agent::AgentRuntime::new(),
            scope,
            private_dir: session.private_dir().clone(),
            session: session.clone(),
            owner: None,
            usage_projection: Some(pool),
            initial_history: vec![],
            workspace_root: temp.path().into(),
            model_profile: profile,
        },
    );
    (temp, agent, owner)
}

mod screenshots;
fn answer(text: &str) -> Value {
    json!({"type":"message","id":"msg_1","role":"assistant","status":"completed","content":[{"type":"output_text","text":text,"annotations":[]}]})
}
fn responses(output: Vec<Value>, status: &str) -> Vec<Value> {
    let envelope = |output: Vec<Value>, status: &str| json!({"id":"resp_1","object":"response","created_at":0,"model":"fixture-model","status":status,"output":output,"tools":[],"usage":{"input_tokens":5,"output_tokens":5,"total_tokens":10},"incomplete_details":if status=="incomplete" { json!({"reason":"max_output_tokens"}) } else {Value::Null}});
    let mut events = vec![
        json!({"type":"response.created","response":envelope(vec![],"in_progress"),"sequence_number":0}),
    ];
    for (index, item) in output.iter().enumerate() {
        events.push(json!({"type":"response.output_item.added","output_index":index,"item":item,"sequence_number":index*2+1}));
        events.push(json!({"type":"response.output_item.done","output_index":index,"item":item,"sequence_number":index*2+2}));
    }
    events.push(json!({"type":if status=="completed" {"response.completed"} else {"response.incomplete"},"sequence_number":99,"response":envelope(output,status)}));
    events
}
fn anthropic(blocks: Vec<Value>, reason: &str) -> Vec<Value> {
    let mut events = vec![
        json!({"type":"message_start","message":{"id":"msg_a","type":"message","role":"assistant","model":"fixture-model","content":[],"stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":5,"output_tokens":0}}}),
    ];
    for (index, block) in blocks.iter().enumerate() {
        events.push(json!({"type":"content_block_start","index":index,"content_block":block}));
        events.push(json!({"type":"content_block_stop","index":index}));
    }
    events.push(json!({"type":"message_delta","delta":{"stop_reason":reason,"stop_sequence":null},"usage":{"output_tokens":5}}));
    events.push(json!({"type":"message_stop"}));
    events
}
async fn finish(owner: &ToolRuntimeOwner) {
    assert!(
        owner
            .shutdown(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
}

#[tokio::test]
async fn responses_plain_reasoning_and_tool_feedback_replay_without_summary_conversion() {
    // DeepSeek's Responses API emits reasoning.content/reasoning_text rather
    // than OpenAI's summary-only form. Preserve the provider item losslessly.
    let reasoning = json!({"type":"reasoning","id":"rs_plain","content":[{"type":"reasoning_text","text":"Inspect before answering"}]});
    let call = json!({"type":"function_call","id":"fc_plain","call_id":"call_plain","name":"lookup","arguments":"{}","status":"completed"});
    let provider = Provider::start(vec![
        responses(vec![reasoning.clone(), call], "completed"),
        responses(vec![answer("Done")], "completed"),
    ])
    .await;
    let tool = Arc::new(Tool::function(
        "lookup",
        "Lookup",
        |_: Value, _: Invocation| async { Ok(ToolOutput::Text("Observed".into())) },
    ));
    let (_temp, agent, owner) = agent(
        ApiProtocol::OpenAiResponses,
        &provider,
        vec![tool],
        SearchMode::Local,
    )
    .await;
    let outcome = agent
        .run_with_stop(
            vec![UserContent::text("Inspect")],
            3,
            None,
            "plain-reasoning",
        )
        .await
        .unwrap();
    assert_eq!(outcome.final_answer, "Done");
    let requests = provider.script.requests.lock();
    let input = requests[1]["input"].as_array().unwrap();
    assert_eq!(
        input.iter().find(|item| item["id"] == "rs_plain"),
        Some(&reasoning)
    );
    assert!(
        input
            .iter()
            .any(|item| item["type"] == "function_call_output" && item["call_id"] == "call_plain")
    );
    drop(requests);
    let rows = ConversationData::query_latest(agent.scope().session().unwrap().read_pool(), 100)
        .await
        .unwrap();
    assert!(rows.items.iter().any(|row|matches!(&row.message,Message::Assistant(message) if message.content.iter().any(|part|matches!(part,AssistantContent::Reasoning(reasoning) if reasoning.text=="Inspect before answering")))));
    finish(&owner).await;
}

#[tokio::test]
async fn responses_search_and_client_call_replay_original_order_ids_and_citations() {
    let call = json!({"type":"function_call","id":"fc_native","call_id":"call_client","name":"lookup","arguments":"{\"q\":\"rust\"}","status":"completed"});
    let hosted = json!({"type":"web_search_call","id":"ws_native","status":"completed","action":{"type":"search","query":"rust"}});
    let mut cited = answer("Rust source");
    cited["content"][0]["annotations"] = json!([{"type":"url_citation","start_index":0,"end_index":4,"title":"Rust","url":"https://www.rust-lang.org/"}]);
    let reasoning = json!({"type":"reasoning","id":"rs_native","summary":[],"encrypted_content":"signed-reasoning"});
    let mut first = responses(
        vec![reasoning.clone(), hosted.clone(), cited, call.clone()],
        "completed",
    );
    first.insert(
        1,
        json!({"type":"response.fixture_extension","opaque":"keep-for-diagnostics"}),
    );
    let provider = Provider::start(vec![first, responses(vec![answer("Done")], "completed")]).await;
    let executions = Arc::new(AtomicUsize::new(0));
    let tool = Tool::function("lookup", "Lookup", {
        let executions = executions.clone();
        move |_: Value, call: Invocation| {
            let executions = executions.clone();
            async move {
                executions.fetch_add(1, Ordering::SeqCst);
                Ok(ToolOutput::Text(call.agent_id))
            }
        }
    });
    let (_temp, agent, owner) = agent(
        ApiProtocol::OpenAiResponses,
        &provider,
        vec![search(), Arc::new(tool)],
        SearchMode::Native,
    )
    .await;
    let out = agent
        .run_with_stop(
            vec![UserContent::text("Search and lookup")],
            4,
            None,
            "run-1",
        )
        .await
        .unwrap();
    assert!(out.status == AgentRunStatus::Completed && out.final_answer == "Done");
    assert_eq!(executions.load(Ordering::SeqCst), 1);
    let requests = provider.script.requests.lock();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["type"] == "web_search")
    );
    let replay = requests[1]["input"].as_array().unwrap();
    let index = |kind: &str| replay.iter().position(|item| item["type"] == kind).unwrap();
    assert!(index("reasoning") < index("web_search_call"));
    assert!(index("web_search_call") < index("function_call"));
    assert_eq!(replay[index("reasoning")], reasoning);
    assert_eq!(replay[index("web_search_call")], hosted);
    assert_eq!(replay[index("function_call")]["id"], call["id"]);
    let results = replay
        .iter()
        .filter(|item| item["type"] == "function_call_output")
        .collect::<Vec<_>>();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["call_id"], "call_client");
    drop(requests);
    let rows = canonical_rows(&agent).await;
    let original = rows
        .iter()
        .find(|row| {
            serde_json::to_string(&row.message)
                .unwrap()
                .contains("ws_native")
        })
        .unwrap();
    let events =
        original.ext_data.as_ref().unwrap()["protocol"]["diagnostic_refs"]["unknown_events"]
            .as_str()
            .unwrap();
    let bytes = crate::storage::conversation::resources::get(
        agent.scope().session().unwrap().read_pool(),
        events,
    )
    .await
    .unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("fixture_extension"));
    let Message::Assistant(message) = &original.message else {
        panic!("assistant")
    };
    assert!(
        message.content.iter().any(
            |block| matches!(block,AssistantContent::Text(text) if !text.citations().is_empty())
        )
    );
    let saved = serde_json::to_value(&original.message).unwrap();
    let restored: Message = serde_json::from_value(saved.clone()).unwrap();
    assert_eq!(saved, serde_json::to_value(restored).unwrap());
    finish(&owner).await;
}

#[tokio::test]
async fn anthropic_pause_resumes_with_original_assistant_and_no_fake_user_or_result() {
    let hosted =
        json!({"type":"server_tool_use","id":"srv_1","name":"web_search","input":{"query":"rust"}});
    let result = json!({"type":"web_search_tool_result","tool_use_id":"srv_1","content":[{"type":"web_search_result","url":"https://www.rust-lang.org/","title":"Rust","encrypted_content":"signed-result"}]});
    let provider = Provider::start(vec![
        anthropic(vec![hosted.clone()], "pause_turn"),
        anthropic(
            vec![result, json!({"type":"text","text":"Done"})],
            "end_turn",
        ),
    ])
    .await;
    let (_temp, agent, owner) = agent(
        ApiProtocol::AnthropicMessages,
        &provider,
        vec![search()],
        SearchMode::Native,
    )
    .await;
    let out = agent
        .run_with_stop(vec![UserContent::text("Search")], 3, None, "run-1")
        .await
        .unwrap();
    assert!(out.status == AgentRunStatus::Completed);
    let requests = provider.script.requests.lock();
    assert_eq!(requests.len(), 2);
    let messages = requests[1]["messages"].as_array().unwrap();
    assert_eq!(messages.last().unwrap()["role"], "assistant");
    assert_eq!(messages.last().unwrap()["content"][0], hosted);
    assert_eq!(
        messages
            .iter()
            .filter(|message| message["role"] == "user")
            .count(),
        1
    );
    assert!(!requests[1].to_string().contains("\"tool_result\""));
    drop(requests);
    finish(&owner).await;
}

#[tokio::test]
async fn explicit_continue_after_unknown_tool_outcome_uses_the_same_agent_without_replay() {
    let uncertain_call = json!({"type":"function_call","id":"fc_uncertain","call_id":"call_uncertain","name":"uncertain","arguments":"{}","status":"completed"});
    let inspect_call = json!({"type":"function_call","id":"fc_inspect","call_id":"call_inspect","name":"inspect","arguments":"{}","status":"completed"});
    let provider = Provider::start(vec![
        responses(vec![uncertain_call], "completed"),
        responses(vec![inspect_call], "completed"),
        responses(vec![answer("Recovered after inspection")], "completed"),
    ])
    .await;
    let executions = Arc::new(AtomicUsize::new(0));
    let uncertain = Tool::function("uncertain", "Unconfirmed external action", {
        let executions = executions.clone();
        move |_: Value, _: Invocation| {
            let executions = executions.clone();
            async move {
                executions.fetch_add(1, Ordering::SeqCst);
                Err(crate::tools::ToolError::OutcomeUnknown(
                    "inspect state before repeating the action".into(),
                ))
            }
        }
    });
    let inspections = Arc::new(AtomicUsize::new(0));
    let inspect = Tool::function("inspect", "Inspect external state", {
        let inspections = inspections.clone();
        move |_: Value, _: Invocation| {
            let inspections = inspections.clone();
            async move {
                inspections.fetch_add(1, Ordering::SeqCst);
                Ok(ToolOutput::Text("External state inspected".into()))
            }
        }
    });
    let (_temp, agent, owner) = agent(
        ApiProtocol::OpenAiResponses,
        &provider,
        vec![Arc::new(uncertain), Arc::new(inspect)],
        SearchMode::Local,
    )
    .await;
    let runtime_id = agent.scope().runtime_state().runtime_id;
    assert!(matches!(
        agent
            .run_with_stop(vec![UserContent::text("Perform action")], 4, None, "run-unknown")
            .await,
        Err(AgentRunError::CompletionError(message)) if message.contains("unconfirmed")
    ));
    assert_eq!(
        provider.script.requests.lock().len(),
        1,
        "unknown effects must stop automatic continuation"
    );
    assert_eq!(executions.load(Ordering::SeqCst), 1);
    assert_eq!(inspections.load(Ordering::SeqCst), 0);
    // Continue submits an empty input to a new run on the existing agent.
    let outcome = agent
        .run_with_stop(vec![], 4, None, "run-continue")
        .await
        .unwrap();
    assert_eq!(outcome.status, AgentRunStatus::Completed);
    assert_eq!(outcome.final_answer, "Recovered after inspection");
    assert_eq!(agent.scope().runtime_state().runtime_id, runtime_id);
    assert_eq!(
        executions.load(Ordering::SeqCst),
        1,
        "the unconfirmed action must not be replayed"
    );
    assert_eq!(inspections.load(Ordering::SeqCst), 1);
    let requests = provider.script.requests.lock();
    assert_eq!(requests.len(), 3);
    let unknown = requests[1]["input"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["type"] == "function_call_output" && item["call_id"] == "call_uncertain")
        .unwrap();
    assert!(
        unknown
            .to_string()
            .contains("inspect state before repeating")
    );
    drop(requests);
    let pool = agent.scope().session().unwrap().conversation_pool();
    let commits: Vec<String> =
        sqlx::query_scalar("SELECT facts_json FROM commits ORDER BY commit_seq")
            .fetch_all(pool)
            .await
            .unwrap();
    let mut finished = vec![];
    for commit in commits {
        for fact in crate::storage::conversation::facts::unpack(
            pool,
            serde_json::from_str(&commit).unwrap(),
        )
        .await
        .unwrap()
        {
            if matches!(fact, dolores_core::agent::journal::Fact::RunFinished { .. }) {
                finished.push(serde_json::to_value(fact).unwrap());
            }
        }
    }
    assert_eq!(finished.len(), 2);
    assert_eq!(
        finished[0]["outcome"]["intent"]["detail"]["kind"],
        "external_outcome_unknown"
    );
    assert_eq!(
        finished[0]["outcome"]["unknown_effects"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        finished[1]["outcome"]["unknown_effects"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    finish(&owner).await;
}

#[tokio::test]
async fn truncated_tool_call_is_budget_exhaustion_and_never_executes() {
    let blocks = vec![json!({"type":"tool_use","id":"tool_1","name":"lookup","input":{}})];
    let mut events = anthropic(blocks, "max_tokens");
    events.remove(2); // No content_block_stop; input is explicitly cut off.
    events.insert(2,json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"q\":"}}));
    let provider = Provider::start(vec![events]).await;
    let executions = Arc::new(AtomicUsize::new(0));
    let tool = Tool::function("lookup", "Lookup", {
        let executions = executions.clone();
        move |_: Value, _: Invocation| {
            let executions = executions.clone();
            async move {
                executions.fetch_add(1, Ordering::SeqCst);
                Ok(ToolOutput::Text("bad".into()))
            }
        }
    });
    let (_temp, agent, owner) = agent(
        ApiProtocol::AnthropicMessages,
        &provider,
        vec![Arc::new(tool)],
        SearchMode::Local,
    )
    .await;
    let out = agent
        .run_with_stop(vec![UserContent::text("lookup")], 3, None, "run-1")
        .await
        .unwrap();
    assert!(out.status == AgentRunStatus::BudgetExhausted);
    assert_eq!(executions.load(Ordering::SeqCst), 0);
    assert_eq!(provider.script.requests.lock().len(), 1);
    finish(&owner).await;
}

#[tokio::test]
async fn partial_stream_error_is_persisted_without_replaying_the_request() {
    let events = vec![
        json!({"type":"response.created","response":{"id":"resp_1","object":"response","model":"fixture-model","status":"in_progress","output":[],"tools":[]}}),
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"message","id":"msg_1","role":"assistant","content":[]}}),
        json!({"type":"response.content_part.added","output_index":0,"content_index":0,"part":{"type":"output_text","text":"","annotations":[]}}),
        json!({"type":"response.output_text.delta","output_index":0,"content_index":0,"delta":"partial answer"}),
        json!({"type":"error","error":{"code":"server_error","message":"controlled failure"}}),
    ];
    let provider = Provider::start(vec![events]).await;
    let (_temp, agent, owner) = agent(
        ApiProtocol::OpenAiResponses,
        &provider,
        vec![],
        SearchMode::Local,
    )
    .await;
    assert!(matches!(
        agent
            .run_with_stop(vec![UserContent::text("hello")], 3, None, "run-1")
            .await,
        Err(AgentRunError::PartialCompletionError(_))
    ));
    assert_eq!(provider.script.requests.lock().len(), 1);
    let rows = canonical_rows(&agent).await;
    let partial = rows
        .iter()
        .find(|row| {
            row.ext_data
                .as_ref()
                .and_then(|data| data.pointer("/protocol/partial"))
                == Some(&Value::Bool(true))
        })
        .unwrap();
    assert!(
        serde_json::to_string(&partial.message)
            .unwrap()
            .contains("partial answer")
    );
    finish(&owner).await;
}

#[tokio::test]
async fn native_client_contract_uses_wire_name_but_executes_original_local_object() {
    struct Echo(Arc<AtomicUsize>);
    #[async_trait::async_trait]
    impl crate::tools::ToolExecutor for Echo {
        async fn execute(
            &self,
            args: Value,
            call: &Invocation,
        ) -> Result<ToolOutput, crate::tools::ToolError> {
            assert_eq!(call.tool_name, "local_bash");
            assert_eq!(args["command"], "echo hello");
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(ToolOutput::Text("hello".into()))
        }
    }
    let provider=Provider::start(vec![anthropic(vec![json!({"type":"tool_use","id":"call_bash","name":"bash","input":{"command":"echo hello"}})],"tool_use"),anthropic(vec![json!({"type":"text","text":"Done"})],"end_turn")]).await;
    let executions = Arc::new(AtomicUsize::new(0));
    let metadata = ToolMetadata::new(
        ToolSchema {
            name: "local_bash".into(),
            description: "Native bash fixture".into(),
            parameters: json!({}),
            strict: None,
        },
        "fixture",
    );
    let tool = Arc::new(Tool::native_client(
        metadata,
        ApiProtocol::AnthropicMessages,
        "bash",
        rig_core::completion::ProviderToolDefinition::new("bash_20250124"),
        Echo(executions.clone()),
    ));
    let (_temp, agent, owner) = agent(
        ApiProtocol::AnthropicMessages,
        &provider,
        vec![tool.clone()],
        SearchMode::Local,
    )
    .await;
    let (model, profile) = agent.port.model.lock().clone();
    let plan = agent.scope().prepare(&profile, &model).unwrap();
    assert!(Arc::ptr_eq(plan.get("bash").unwrap(), &tool));
    assert!(!plan.has_provider_execution());
    agent
        .run_with_stop(vec![UserContent::text("run")], 3, None, "run-1")
        .await
        .unwrap();
    assert_eq!(executions.load(Ordering::SeqCst), 1);
    let requests = provider.script.requests.lock();
    assert_eq!(requests[0]["tools"][0]["type"], "bash_20250124");
    let result = requests[1]["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(result["role"], "user");
    assert_eq!(result["content"][0]["type"], "tool_result");
    assert_eq!(result["content"][0]["tool_use_id"], "call_bash");
    drop(requests);
    finish(&owner).await;
}

#[tokio::test]
async fn a_lost_root_opening_waiter_can_rejoin_the_same_owned_initialization() {
    let provider = Provider::start(vec![responses(vec![answer("Done")], "completed")]).await;
    let (_temp, agent, owner) = agent(
        ApiProtocol::OpenAiResponses,
        &provider,
        vec![],
        SearchMode::Local,
    )
    .await;
    let agent = Arc::new(agent);
    let mut transaction = agent.session.conversation_pool().begin().await.unwrap();
    sqlx::query("CREATE TABLE opening_fence(value TEXT)")
        .execute(&mut *transaction)
        .await
        .unwrap();
    let opening = {
        let agent = agent.clone();
        tokio::spawn(async move { agent.runtime().await })
    };
    tokio::time::timeout(Duration::from_secs(2), async {
        while agent.kernel.get(agent.id()).is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(!opening.is_finished());
    opening.abort();
    assert!(matches!(opening.await, Err(error) if error.is_cancelled()));
    transaction.rollback().await.unwrap();
    let runtime = tokio::time::timeout(Duration::from_secs(3), agent.runtime())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(runtime.id(), agent.id());
    let (run, _) = runtime
        .start(
            InputSubmission::new(vec![UserContent::text("hello")]),
            RunLimits::default(),
        )
        .await
        .unwrap();
    assert_eq!(run.wait().await.unwrap().intent, EndIntent::Completed);
    assert!(
        runtime
            .shutdown_until(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
    finish(&owner).await;
}

#[tokio::test]
async fn empty_and_reasoning_only_turns_fail_without_answer_index_and_can_continue() {
    for protocol in [
        ApiProtocol::OpenAiResponses,
        ApiProtocol::AnthropicMessages,
        ApiProtocol::OpenAiChatCompletions,
    ] {
        for kind in ["empty", "blank", "reasoning"] {
            let first = match protocol {
                ApiProtocol::OpenAiResponses => responses(
                    match kind {
                        "empty" => vec![],
                        "blank" => vec![answer(" \n")],
                        _ => vec![
                            json!({"type":"reasoning","id":"rs_empty","summary":[{"type":"summary_text","text":"thinking only"}],"encrypted_content":"cipher"}),
                        ],
                    },
                    "completed",
                ),
                ApiProtocol::AnthropicMessages => anthropic(
                    match kind {
                        "empty" => vec![],
                        "blank" => vec![json!({"type":"text","text":" \n"})],
                        _ => vec![
                            json!({"type":"thinking","thinking":"thinking only","signature":"sig"}),
                        ],
                    },
                    "end_turn",
                ),
                ApiProtocol::OpenAiChatCompletions => {
                    let delta = match kind {
                        "empty" => json!({"role":"assistant"}),
                        "blank" => json!({"content":" \n"}),
                        _ => json!({"reasoning_content":"thinking only"}),
                    };
                    vec![
                        json!({"id":"empty","model":"fixture-model","choices":[{"index":0,"delta":delta,"finish_reason":null}]}),
                        json!({"id":"empty","model":"fixture-model","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}),
                    ]
                }
            };
            let provider = Provider::start(vec![first, thinking_turn(protocol, 1, false)]).await;
            let (_temp, agent, owner) = agent(protocol, &provider, vec![], SearchMode::Local).await;
            let error = agent
                .run_with_stop(vec![UserContent::text("Answer")], 3, None, "empty-run")
                .await
                .unwrap_err();
            assert!(
                error.to_string().contains("without a visible reply"),
                "{protocol:?}/{kind}: {error}"
            );
            assert_eq!(
                provider.script.requests.lock().len(),
                1,
                "empty replies must not replay requests automatically"
            );
            let session = agent.scope().session().unwrap();
            let page = ConversationData::query_latest(session.read_pool(), 100)
                .await
                .unwrap();
            assert!(
                matches!(page.run.unwrap().resolution,Some(EndIntent::Failed(dolores_core::agent::Failure{kind,..})) if kind=="empty_reply")
            );
            assert!(!page.items.iter().any(|row| row.is_final_response));
            let (reopened, reopened_owner) = reopen_agent(&agent, vec![]).await;
            let out = reopened
                .run_with_stop(vec![], 3, None, "continued-run")
                .await
                .unwrap();
            assert_eq!(out.final_answer, "Done", "{protocol:?}/{kind}");
            assert_eq!(out.status, AgentRunStatus::Completed);
            let page = ConversationData::query_latest(session.read_pool(), 100)
                .await
                .unwrap();
            assert!(matches!(
                page.run.unwrap().resolution,
                Some(EndIntent::Completed)
            ));
            assert_eq!(
                page.items
                    .iter()
                    .filter(|row| row.is_final_response)
                    .count(),
                1
            );
            finish(&owner).await;
            finish(&reopened_owner).await;
        }
    }
}

fn thinking_turn(protocol: ApiProtocol, step: usize, tool: bool) -> Vec<Value> {
    let thought = format!("reason-{step}: thinking mentions fake_tool(), which must never execute");
    match protocol {
        ApiProtocol::OpenAiResponses => {
            let thinking = json!({"type":"reasoning","id":format!("rs_{step}"),"summary":[{"type":"summary_text","text":thought}],"encrypted_content":format!("cipher-{step}")});
            let content = if tool {
                json!({"type":"function_call","id":format!("fc_{step}"),"call_id":format!("call_{step}"),"name":"inspect","arguments":"{}","status":"completed"})
            } else {
                answer("Done")
            };
            responses(vec![thinking, content], "completed")
        }
        ApiProtocol::AnthropicMessages => {
            let thinking = json!({"type":"thinking","thinking":thought,"signature":format!("signature-{step}")});
            let content = if tool {
                json!({"type":"tool_use","id":format!("call_{step}"),"name":"inspect","input":{}})
            } else {
                json!({"type":"text","text":"Done"})
            };
            anthropic(
                vec![thinking, content],
                if tool { "tool_use" } else { "end_turn" },
            )
        }
        ApiProtocol::OpenAiChatCompletions => {
            let chunk = |delta: Value, finish: Value| json!({"id":format!("chat_{step}"),"object":"chat.completion.chunk","created":0,"model":"fixture-model","choices":[{"index":0,"delta":delta,"finish_reason":finish}]});
            let mut events = vec![chunk(
                json!({"role":"assistant","reasoning_content":thought}),
                Value::Null,
            )];
            if tool {
                events.push(chunk(json!({"tool_calls":[{"index":0,"id":format!("call_{step}"),"type":"function","function":{"name":"inspect","arguments":"{"}}]}), Value::Null));
                events.push(chunk(
                    json!({"tool_calls":[{"index":0,"function":{"arguments":"}"}}]}),
                    Value::Null,
                ));
            } else {
                events.push(chunk(json!({"content":"Done"}), Value::Null));
            }
            events.push(chunk(
                json!({}),
                json!(if tool { "tool_calls" } else { "stop" }),
            ));
            events
        }
    }
}

async fn reopen_agent(
    prior: &ExecutionAgent,
    tools: Vec<Arc<Tool>>,
) -> (ExecutionAgent, ToolRuntimeOwner) {
    let (model, profile) = prior.port.model.lock().clone();
    let session = prior.scope().session().unwrap().clone();
    assert!(
        prior
            .runtime()
            .await
            .unwrap()
            .shutdown_until(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
    let scope = Scope::root(session.clone(), tools).unwrap();
    let owner = ToolRuntimeOwner::new(scope.domain.clone());
    let context = crate::context::render_system("Test system", "Test", &[], session.root());
    let reopened = ExecutionAgent::new(
        session.session_id().into(),
        context,
        model,
        ExecutionAgentServices {
            runtime: dolores_core::agent::AgentRuntime::new(),
            scope,
            private_dir: session.private_dir().clone(),
            session: session.clone(),
            owner: None,
            workspace_root: session.root().into(),
            model_profile: profile,
            usage_projection: Some(session.conversation_pool().clone()),
            initial_history: vec![],
        },
    );
    (reopened, owner)
}

#[tokio::test]
async fn interleaved_reasoning_is_lossless_across_tools_and_journal_reopen_in_all_protocols() {
    for protocol in [
        ApiProtocol::OpenAiResponses,
        ApiProtocol::AnthropicMessages,
        ApiProtocol::OpenAiChatCompletions,
    ] {
        let provider = Provider::start(vec![
            thinking_turn(protocol, 1, true),
            thinking_turn(protocol, 2, true),
            thinking_turn(protocol, 3, false),
            thinking_turn(protocol, 4, false),
        ])
        .await;
        let calls = Arc::new(AtomicUsize::new(0));
        let tool = Arc::new(Tool::function("inspect", "Inspect state", {
            let calls = calls.clone();
            move |_: Value, _: Invocation| {
                let calls = calls.clone();
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(ToolOutput::Text("inspected".into()))
                }
            }
        }));
        let (_temp, agent, owner) =
            agent(protocol, &provider, vec![tool.clone()], SearchMode::Local).await;
        {
            let mut model = agent.port.model.lock();
            model.1.additional_params = match protocol {
                ApiProtocol::AnthropicMessages => json!({"thinking":{"type":"adaptive"}}),
                ApiProtocol::OpenAiChatCompletions => json!({"thinking":{"type":"enabled"}}),
                _ => json!({"reasoning":{"effort":"high"}}),
            };
        }
        let out = agent
            .run_with_stop(
                vec![UserContent::text("Inspect twice, thinking between actions")],
                4,
                None,
                "interleaved",
            )
            .await
            .unwrap();
        assert_eq!(out.status, AgentRunStatus::Completed);
        assert_eq!(out.final_answer, "Done");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(provider.script.requests.lock().len(), 3);
        let (reopened, reopened_owner) = reopen_agent(&agent, vec![tool]).await;
        finish(&owner).await;
        assert_eq!(
            reopened
                .run_with_stop(vec![], 4, None, "after-reopen")
                .await
                .unwrap()
                .final_answer,
            "Done"
        );
        let requests = provider.script.requests.lock();
        for index in [2, 3] {
            let request = &requests[index];
            match protocol {
                ApiProtocol::OpenAiResponses => {
                    let input = request["input"].as_array().unwrap();
                    for step in 1..=2 {
                        let thought = input
                            .iter()
                            .find(|part| {
                                part["type"] == "reasoning" && part["id"] == format!("rs_{step}")
                            })
                            .unwrap();
                        assert_eq!(thought["encrypted_content"], format!("cipher-{step}"));
                        assert_eq!(
                            input
                                .iter()
                                .filter(|part| part["type"] == "function_call_output"
                                    && part["call_id"] == format!("call_{step}"))
                                .count(),
                            1
                        );
                    }
                }
                ApiProtocol::AnthropicMessages => {
                    let parts = request["messages"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter_map(|message| message["content"].as_array())
                        .flatten()
                        .collect::<Vec<_>>();
                    for step in 1..=2 {
                        let thought = parts
                            .iter()
                            .find(|part| {
                                part["type"] == "thinking"
                                    && part["thinking"]
                                        .as_str()
                                        .is_some_and(|s| s.starts_with(&format!("reason-{step}:")))
                            })
                            .unwrap();
                        assert_eq!(thought["signature"], format!("signature-{step}"));
                        assert_eq!(
                            parts
                                .iter()
                                .filter(|part| part["type"] == "tool_result"
                                    && part["tool_use_id"] == format!("call_{step}"))
                                .count(),
                            1
                        );
                    }
                }
                ApiProtocol::OpenAiChatCompletions => {
                    let messages = request["messages"].as_array().unwrap();
                    for step in 1..=2 {
                        assert!(messages.iter().any(|message| {
                            message["role"] == "assistant"
                                && message["reasoning_content"]
                                    .as_str()
                                    .is_some_and(|s| s.starts_with(&format!("reason-{step}:")))
                        }));
                        assert_eq!(
                            messages
                                .iter()
                                .filter(|message| message["role"] == "tool"
                                    && message["tool_call_id"] == format!("call_{step}"))
                                .count(),
                            1
                        );
                    }
                }
            }
        }
        drop(requests);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "reopening must not replay any external operation"
        );
        finish(&reopened_owner).await;
    }
}

#[tokio::test]
async fn interleaved_rounds_share_one_budget_and_never_expose_progress_as_the_final_answer() {
    let protocol = ApiProtocol::OpenAiResponses;
    let provider = Provider::start(vec![
        thinking_turn(protocol, 1, true),
        thinking_turn(protocol, 2, true),
    ])
    .await;
    let calls = Arc::new(AtomicUsize::new(0));
    let tool = Tool::function("inspect", "Inspect", {
        let calls = calls.clone();
        move |_: Value, _: Invocation| {
            let calls = calls.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(ToolOutput::Text("state".into()))
            }
        }
    });
    let (_temp, agent, owner) =
        agent(protocol, &provider, vec![Arc::new(tool)], SearchMode::Local).await;
    let out = agent
        .run_with_stop(
            vec![UserContent::text("Inspect repeatedly")],
            2,
            None,
            "budget",
        )
        .await
        .unwrap();
    assert_eq!(out.status, AgentRunStatus::MaxTurns);
    assert!(out.final_answer.is_empty());
    assert_eq!(provider.script.requests.lock().len(), 2);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    finish(&owner).await;
}

#[tokio::test]
async fn duplicate_call_identities_fail_without_execution_and_do_not_poison_continue() {
    let call = |id: &str| json!({"type":"function_call","id":id,"call_id":"duplicate","name":"inspect","arguments":"{}","status":"completed"});
    let provider = Provider::start(vec![
        responses(vec![call("fc_a"), call("fc_b")], "completed"),
        responses(vec![answer("Recovered")], "completed"),
    ])
    .await;
    let calls = Arc::new(AtomicUsize::new(0));
    let tool = Tool::function("inspect", "Inspect", {
        let calls = calls.clone();
        move |_: Value, _: Invocation| {
            let calls = calls.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(ToolOutput::Text("bad".into()))
            }
        }
    });
    let (_temp, agent, owner) = agent(
        ApiProtocol::OpenAiResponses,
        &provider,
        vec![Arc::new(tool)],
        SearchMode::Local,
    )
    .await;
    let rejected = agent
        .run_with_stop(vec![UserContent::text("inspect")], 3, None, "duplicate")
        .await;
    assert!(
        matches!(&rejected, Err(AgentRunError::ProtocolError(_))),
        "{rejected:?}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        agent
            .run_with_stop(vec![], 3, None, "recover")
            .await
            .unwrap()
            .final_answer,
        "Recovered"
    );
    assert!(
        !provider.script.requests.lock()[1]["input"]
            .as_array()
            .unwrap()
            .iter()
            .any(|part| part["type"] == "function_call")
    );
    finish(&owner).await;
}

#[tokio::test]
async fn a_failed_stream_keeps_partial_thinking_but_never_executes_its_observed_call() {
    let mut events = thinking_turn(ApiProtocol::OpenAiResponses, 1, true);
    events.pop();
    events.push(json!({"type":"error","error":{"code":"server_error","message":"stream failed after announcing a tool"}}));
    let provider = Provider::start(vec![
        events,
        responses(vec![answer("Recovered")], "completed"),
    ])
    .await;
    let calls = Arc::new(AtomicUsize::new(0));
    let tool = Tool::function("inspect", "Inspect", {
        let calls = calls.clone();
        move |_: Value, _: Invocation| {
            let calls = calls.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(ToolOutput::Text("bad".into()))
            }
        }
    });
    let (_temp, agent, owner) = agent(
        ApiProtocol::OpenAiResponses,
        &provider,
        vec![Arc::new(tool)],
        SearchMode::Local,
    )
    .await;
    assert!(matches!(
        agent
            .run_with_stop(
                vec![UserContent::text("inspect")],
                3,
                None,
                "partial-thinking"
            )
            .await,
        Err(AgentRunError::PartialCompletionError(_))
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(provider.script.requests.lock().len(), 1);
    let rows =
        ConversationData::get_epoch(agent.scope().session().unwrap().conversation_pool(), None)
            .await
            .unwrap();
    assert!(rows.iter().any(|row| matches!(&row.message,Message::Assistant(assistant) if assistant.content.iter().any(|part|matches!(part,AssistantContent::Reasoning(reasoning) if reasoning.text.contains("reason-1:"))))));
    assert_eq!(
        agent
            .run_with_stop(vec![], 3, None, "after-partial")
            .await
            .unwrap()
            .final_answer,
        "Recovered"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    finish(&owner).await;
}
