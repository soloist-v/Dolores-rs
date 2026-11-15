//! Real tool dispatch, two session SQLite journals, and the Responses codec.
use super::*;
use axum::{Json, Router, body::Body, extract::State, response::Response, routing::post};
use dolores_infra::{
    domain::request::CreateSessionReq,
    model::{ApiProtocol, ModelCapabilities},
};
use rig_core::message::UserContent;
use serde_json::{Value, json};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{net::TcpListener, sync::Semaphore, time::timeout};

struct Script {
    root_count: AtomicUsize,
    child_count: AtomicUsize,
    requests: Mutex<Vec<Value>>,
    root_id: Mutex<String>,
    child_id: Mutex<String>,
    child_run: Mutex<String>,
    child_started: Semaphore,
    ids_ready: Semaphore,
}
fn sse(item: Value) -> String {
    let envelope = |output: Value, status: &str| json!({"id":"response","object":"response","created_at":0,"model":"fixture","status":status,"output":output,"tools":[],"usage":{"input_tokens":5,"output_tokens":5,"total_tokens":10}});
    vec![json!({"type":"response.created","sequence_number":0,"response":envelope(json!([]),"in_progress")}),json!({"type":"response.output_item.added","sequence_number":1,"output_index":0,"item":item}),json!({"type":"response.output_item.done","sequence_number":2,"output_index":0,"item":item}),json!({"type":"response.completed","sequence_number":3,"response":envelope(json!([item]),"completed")})].into_iter().map(|v|format!("event: {}\ndata: {v}\n\n",v["type"].as_str().unwrap())).collect()
}
fn call(id: &str, args: Value) -> Value {
    tool_call("agent", id, args)
}
fn tool_call(name: &str, id: &str, args: Value) -> Value {
    json!({"type":"function_call","id":id,"call_id":id,"name":name,"arguments":args.to_string(),"status":"completed"})
}
fn answer(text: &str) -> Value {
    json!({"type":"message","id":"answer","role":"assistant","status":"completed","content":[{"type":"output_text","text":text,"annotations":[]}]})
}
async fn reply(State(script): State<Arc<Script>>, Json(request): Json<Value>) -> Response {
    let child = request
        .to_string()
        .contains("You are a Dolores agent collaborating");
    script.requests.lock().unwrap().push(request);
    let item = if child {
        let count = script.child_count.fetch_add(1, Ordering::SeqCst);
        match count {
            0 => {
                script.child_started.add_permits(1);
                script.ids_ready.acquire().await.unwrap().forget();
                call(
                    "child-question",
                    json!({"action":"send","agent_id":script.root_id.lock().unwrap().clone(),"message":"Need clarification"}),
                )
            }
            1 => call("child-inbox", json!({"action":"wait","timeout_ms":2000})),
            2 => tool_call(
                "write_file",
                "child-write",
                json!({"path":"shared.txt","content":"from child\n"}),
            ),
            _ => answer("Verified child evidence"),
        }
    } else {
        let count = script.root_count.fetch_add(1, Ordering::SeqCst);
        match count {
            0 => call(
                "spawn",
                json!({"action":"spawn","task":"Investigate a focused case","title":"Research"}),
            ),
            1 => call(
                "wait-for-question",
                json!({"action":"wait","timeout_ms":2000}),
            ),
            2 => call(
                "parent-reply",
                json!({"action":"send","agent_id":script.child_id.lock().unwrap().clone(),"message":"Clarified; proceed"}),
            ),
            3 => call(
                "join-child",
                json!({"action":"wait","run_ids":[script.child_run.lock().unwrap().clone()],"timeout_ms":2000}),
            ),
            4 => tool_call(
                "edit_file",
                "parent-edit",
                json!({"path":"shared.txt","edits":[{"old_text":"from child","new_text":"integrated by parent"}]}),
            ),
            _ => answer("Integrated verified evidence"),
        }
    };
    Response::builder()
        .header("content-type", "text/event-stream")
        .body(Body::from(sse(item)))
        .unwrap()
}

#[tokio::test]
async fn parent_and_child_exchange_messages_using_shared_tools_and_frozen_model_then_close_the_tree()
 {
    let script = Arc::new(Script {
        root_count: AtomicUsize::new(0),
        child_count: AtomicUsize::new(0),
        requests: Default::default(),
        root_id: Default::default(),
        child_id: Default::default(),
        child_run: Default::default(),
        child_started: Semaphore::new(0),
        ids_ready: Semaphore::new(0),
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = tokio::spawn({
        let script = script.clone();
        async move {
            axum::serve(
                listener,
                Router::new()
                    .route("/v1/responses", post(reply))
                    .with_state(script),
            )
            .await
            .unwrap();
        }
    });
    let temp = tempfile::tempdir().unwrap();
    let service = CoreService::new(temp.path().join("data")).await.unwrap();
    service
        .upsert_provider(ProviderData {
            id: "provider".into(),
            name: "fixture".into(),
            icon_data: vec![],
            icon_media_type: String::new(),
            base_url: endpoint,
            key: "fixture".into(),
            api_protocol: ApiProtocol::OpenAiResponses,
        })
        .await
        .unwrap();
    let model = ModelData {
        id: "model".into(),
        provider_id: "provider".into(),
        name: "fixture".into(),
        api_model: "frozen-model".into(),
        api_protocol: ApiProtocol::OpenAiResponses,
        capabilities: ModelCapabilities::default(),
        is_default: true,
        max_retries: 0,
        max_context_tokens: None,
        max_completion_tokens: None,
        max_parallel_tool_calls: 2,
        temperature: 0.0,
        additional_params_schema: json!({}),
        default_additional_params: json!({}),
    };
    service.upsert_model(model.clone()).await.unwrap();
    let mut wrong = model;
    wrong.id = "wrong-child-default".into();
    wrong.api_model = "must-not-use-this-model".into();
    wrong.is_default = false;
    service.upsert_model(wrong).await.unwrap();
    let summary = service
        .create_session(CreateSessionReq {
            input_source: None,
            user_input: None,
            workspace_dir: None,
            session_context: None,
        })
        .await
        .unwrap();
    let root_id = summary.session.id;
    *script.root_id.lock().unwrap() = root_id.clone();
    let mut config = (**service.ctx.data_home().get_config()).clone();
    config.default.main = Some("wrong-child-default".into());
    service.update_config(config).await.unwrap();
    service
        .send_input(dolores_infra::domain::request::SendInputReq {
            input_source: None,
            session_id: root_id.clone(),
            command_key: None,
            run_id: None,
            user_input: vec![UserContent::text("Coordinate the investigation")],
        })
        .await
        .unwrap();

    timeout(Duration::from_secs(5), script.child_started.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    let page = service
        .agent_directory(&root_id, None)
        .await
        .unwrap()
        .unwrap();
    let child = page
        .agents
        .iter()
        .find(|n| n.parent_id.as_deref() == Some(&root_id))
        .unwrap();
    let child_id = child.id.clone();
    let child_run = child.current_run_id.clone().unwrap();
    let overview = service
        .agent_overview(crate::api::AgentOverviewRequest {
            selected_agent_id: Some(child_id.clone()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(overview.groups.len(), 1);
    assert_eq!(overview.counts.running + overview.counts.waiting, 2);
    let selected = overview.selected.unwrap();
    assert_eq!(selected.agent.activity, "calling_model");
    assert_eq!(
        selected.agent.task.unwrap().summary,
        "Investigate a focused case"
    );
    let observing = service
        .agent_conversation(&child_id, None, None)
        .await
        .unwrap();
    assert_eq!(
        observing.snapshot.as_of_commit,
        observing.preview.source.commit_seq
    );
    assert_eq!(
        observing.snapshot.generation,
        observing.preview.source.generation
    );
    assert_eq!(
        observing.timeline.as_ref().unwrap().snapshot.as_of_commit,
        observing.snapshot.as_of_commit
    );
    *script.child_id.lock().unwrap() = child_id.clone();
    *script.child_run.lock().unwrap() = child_run;
    let root_handle = service.ctx.agent_manager().get(&root_id).unwrap();
    let child_handle = service.ctx.agent_manager().get(&child_id).unwrap();
    let root_tools = root_handle.scope().tools();
    let child_tools = child_handle.scope().tools();
    assert_eq!(root_tools.len(), child_tools.len());
    for parent in root_tools {
        assert!(
            child_tools
                .iter()
                .any(|child| child.name() == parent.name() && Arc::ptr_eq(child, &parent)),
            "{} was rebuilt instead of inherited",
            parent.name()
        );
    }
    script.ids_ready.add_permits(1);
    let run = root_handle.current_run().unwrap();
    let outcome = timeout(Duration::from_secs(10), run.wait())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        outcome.resolution(),
        dolores_core::agent::EndIntent::Completed,
        "{outcome:?}"
    );
    assert_eq!(outcome.final_answer, "Integrated verified evidence");
    assert!(service.ctx.agent_manager().get(&child_id).is_none());
    let requests = script.requests.lock().unwrap();
    assert!(requests.iter().all(|r| r["model"] == "frozen-model"));
    let encoded = requests
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        encoded.contains("Need clarification")
            && encoded.contains("Clarified; proceed")
            && encoded.contains("Verified child evidence")
    );
    drop(requests);
    let store = service
        .ctx
        .data_home()
        .open_session(&root_id)
        .await
        .unwrap();
    let changes = service.file_changes(&root_id, None).await.unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].run_id, run.id());
    assert_eq!(changes[0].files.len(), 1);
    assert_eq!((changes[0].additions, changes[0].deletions), (1, 0));
    let patch = service
        .file_change_diff(&root_id, run.id(), "shared.txt")
        .await
        .unwrap()
        .patch;
    assert!(patch.contains("+integrated by parent"), "{patch}");
    assert!(!patch.contains("+from child"));
    let mutations: Vec<(String, String, String)> =
        sqlx::query_as("SELECT agent_id,run_id,scope_id FROM file_mutations ORDER BY seq")
            .fetch_all(store.read_pool())
            .await
            .unwrap();
    assert_eq!(mutations.len(), 2);
    assert_eq!(mutations[0].0, child_id);
    assert_ne!(mutations[0].1, run.id());
    assert_eq!(mutations[0].2, run.id());
    assert_eq!(mutations[1].0, root_id);
    let child_store = service
        .ctx
        .data_home()
        .open_session(&child_id)
        .await
        .unwrap();
    let child_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM file_mutations")
        .fetch_one(child_store.read_pool())
        .await
        .unwrap();
    assert_eq!(child_rows, 0); // inherited tools retain one root evidence store
    let origins: Vec<String> =
        sqlx::query_scalar("SELECT json_extract(origin_json,'$.kind') FROM input_sources")
            .fetch_all(store.read_pool())
            .await
            .unwrap();
    assert!(origins.contains(&"agent".into()) && origins.contains(&"runtime_notice".into()));
    let sealing: i64 = sqlx::query_scalar(
        "SELECT commit_seq FROM agent_control_records WHERE event_kind='scope_closed'",
    )
    .fetch_one(store.read_pool())
    .await
    .unwrap();
    let finished: i64 = sqlx::query_scalar("SELECT finished_commit_seq FROM runs WHERE run_id=?")
        .bind(run.id())
        .fetch_one(store.read_pool())
        .await
        .unwrap();
    assert!(sealing < finished);
    let message_id: String = sqlx::query_scalar(
        "SELECT message_id FROM agent_control_records WHERE event_kind='delivery_prepared' LIMIT 1",
    )
    .fetch_one(store.read_pool())
    .await
    .unwrap();
    let delivery = service
        .agent_delivery(&root_id, &message_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(delivery["status"], "settled");
    assert_eq!(delivery["receipt"]["origin"]["kind"], "agent");
    let next = service
        .send_input(dolores_infra::domain::request::SendInputReq {
            input_source: None,
            session_id: root_id.clone(),
            command_key: None,
            run_id: None,
            user_input: vec![UserContent::text("A different task ".repeat(300))],
        })
        .await
        .unwrap();
    timeout(
        Duration::from_secs(5),
        root_handle.run(&next.run_id).unwrap().wait(),
    )
    .await
    .unwrap()
    .unwrap();
    let old = service
        .agent_directory(&root_id, Some(run.id()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        old.agents
            .iter()
            .find(|a| a.id == root_id)
            .unwrap()
            .task
            .as_ref()
            .unwrap()
            .summary,
        "Coordinate the investigation"
    );
    assert!(service.ctx.agent_manager().stop_all().await.is_empty());
    let settled = service
        .agent_conversation(
            &child_id,
            observing.preview.cursor.as_deref(),
            Some(observing.snapshot),
        )
        .await
        .unwrap();
    assert!(settled.timeline.is_some());
    assert!(settled.preview.reset && settled.preview.parts.is_empty());
    assert_eq!(
        settled.timeline.as_ref().unwrap().snapshot.as_of_commit,
        settled.preview.source.commit_seq
    );
    assert!(
        service
            .agent_conversation(&child_id, None, Some(settled.snapshot))
            .await
            .unwrap()
            .timeline
            .is_none()
    );
    let overview = service.agent_overview(Default::default()).await.unwrap();
    assert_eq!(
        overview.counts.running + overview.counts.waiting + overview.counts.idle,
        0
    );
    assert!(
        overview.groups[0]
            .agents
            .iter()
            .all(|entry| entry.agent.lifecycle
                == dolores_core::agent::cooperation::AgentLifecycle::Closed)
    );
    let latest = service
        .agent_directory(&root_id, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(latest.agents.len(), 1);
    assert_eq!(
        latest.agents[0].task.as_ref().unwrap().summary,
        "A different task "
            .repeat(300)
            .chars()
            .take(240)
            .collect::<String>()
    );
    let historical = service
        .agent_directory(&root_id, Some(run.id()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        historical
            .agents
            .iter()
            .find(|n| n.id == child_id)
            .unwrap()
            .activity,
        "closed"
    );
    server.abort();
}
