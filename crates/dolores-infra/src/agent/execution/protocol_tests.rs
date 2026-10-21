//! Exercise the production runner and Rig codec against scripted HTTP/SSE.
use super::*;
use crate::{
    database::model::ConversationData,
    model::{ModelCapabilities, create_completion_model, tools::SearchMode},
    storage::SessionStore,
    tools::{ProviderCapability, Tool, ToolMetadata, ToolRuntimeOwner, ToolSchema},
};
use axum::{Json, Router, extract::State, response::IntoResponse, routing::post};
use std::{
    collections::{BTreeSet, VecDeque},
    sync::atomic::{AtomicUsize, Ordering},
};
use tokio::{
    net::TcpListener,
    task::JoinHandle,
    time::{Duration, Instant},
};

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
                    .map(|event| {
                        format!(
                            "event: {}\ndata: {event}\n\n",
                            event["type"].as_str().unwrap()
                        )
                    })
                    .collect()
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
    let scope = Scope::root(session.clone(), tools, BTreeSet::new()).unwrap();
    let owner = ToolRuntimeOwner::new(scope.domain.clone());
    let context = Arc::new(parking_lot::Mutex::new(AgentContext::new(
        "Test system",
        "Test",
        vec![],
        temp.path(),
        vec![],
    )));
    scope.attach_context(context.clone()).unwrap();
    let mut model =
        create_completion_model(protocol, &provider.url, "fixture-key", "fixture-model").unwrap();
    // Only the fixture transport is local; compile capabilities with an official identity.
    model.base_url = match protocol {
        ApiProtocol::AnthropicMessages => "https://api.anthropic.com/v1",
        _ => "https://api.openai.com/v1",
    }
    .into();
    let mut capabilities = ModelCapabilities::default();
    capabilities.web_search = mode;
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
            scope,
            private_dir: session.private_dir().clone(),
            conversation_store: session.get_conversation_store(),
            workspace_root: temp.path().into(),
            model_profile: profile,
            epoch: 0,
            data_home_pool: pool,
        },
    );
    (temp, agent, owner)
}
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
    let (_temp, mut agent, owner) = agent(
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
    assert!(
        matches!(out,ExecutionRunOut::RunFinished(result) if result.status==AgentRunStatus::Completed && result.final_answer=="Done")
    );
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
    let rows =
        ConversationData::get_epoch(agent.scope.session().unwrap().conversation_pool(), None)
            .await
            .unwrap();
    let original = rows
        .iter()
        .find(|row| {
            row.ext_data
                .as_ref()
                .and_then(|data| data.pointer("/protocol/response"))
                .is_some_and(|response| response.to_string().contains("ws_native"))
        })
        .unwrap();
    assert!(
        original.ext_data.as_ref().unwrap()["protocol"]["unknown_events"]
            .to_string()
            .contains("fixture_extension")
    );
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
    let (_temp, mut agent, owner) = agent(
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
    assert!(
        matches!(out,ExecutionRunOut::RunFinished(result) if result.status==AgentRunStatus::Completed)
    );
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
    let (_temp, mut agent, owner) = agent(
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
    assert!(
        matches!(out,ExecutionRunOut::RunFinished(result) if result.status==AgentRunStatus::BudgetExhausted)
    );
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
    let (_temp, mut agent, owner) = agent(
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
    let rows =
        ConversationData::get_epoch(agent.scope.session().unwrap().conversation_pool(), None)
            .await
            .unwrap();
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
    let (_temp, mut agent, owner) = agent(
        ApiProtocol::AnthropicMessages,
        &provider,
        vec![tool.clone()],
        SearchMode::Local,
    )
    .await;
    let plan = agent
        .scope
        .prepare(&agent.model_profile, &agent.model)
        .unwrap();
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
