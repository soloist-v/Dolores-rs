//! A real managed Agent grows its frozen tool set through a Responses fixture.
use super::*;
use axum::{
    Json, Router,
    body::Body,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
};
use dolores_infra::{
    domain::request::{CreateSessionReq, SendInputReq},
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
use tokio::{net::TcpListener, time::timeout};
struct Script {
    endpoint: String,
    step: AtomicUsize,
    mcp_calls: AtomicUsize,
    requests: Mutex<Vec<Value>>,
}
fn sse(item: Value) -> String {
    let response = |output: Value, status: &str| json!({"id":"fixture","object":"response","created_at":0,"model":"fixture","status":status,"output":output,"tools":[],"usage":{"input_tokens":5,"output_tokens":5,"total_tokens":10}});
    vec![json!({"type":"response.created","sequence_number":0,"response":response(json!([]),"in_progress")}),json!({"type":"response.output_item.added","sequence_number":1,"output_index":0,"item":item}),json!({"type":"response.output_item.done","sequence_number":2,"output_index":0,"item":item}),json!({"type":"response.completed","sequence_number":3,"response":response(json!([item]),"completed")})].into_iter().map(|e|format!("event: {}\ndata: {e}\n\n",e["type"].as_str().unwrap())).collect()
}
fn revision(value: &Value) -> Option<String> {
    if let Some(revision) = value.get("revision").and_then(Value::as_str) {
        return Some(revision.into());
    }
    match value {
        Value::Object(map) => map.values().find_map(revision),
        Value::Array(values) => values.iter().find_map(revision),
        Value::String(text) => serde_json::from_str::<Value>(text)
            .ok()
            .as_ref()
            .and_then(revision),
        _ => None,
    }
}
fn call(name: &str, args: Value) -> Value {
    let id = uuid::Uuid::now_v7().to_string();
    json!({"type":"function_call","id":id,"call_id":id,"name":name,"arguments":args.to_string(),"status":"completed"})
}
async fn model(State(script): State<Arc<Script>>, Json(request): Json<Value>) -> Response {
    let step = script.step.fetch_add(1, Ordering::SeqCst);
    let has = |name: &str| {
        request["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == name)
    };
    let item = match step {
        0 => {
            assert!(has("mcp"));
            assert!(!has("mcp-self_added-echo"));
            call(
                "mcp",
                json!({"action":"register","id":"self-added","name":"Self added","server":{"type":"streamable_http","config":{"url":format!("{}/mcp",script.endpoint)}}}),
            )
        }
        1 => {
            assert!(
                has("mcp-self_added-echo"),
                "input: {} ; tools: {}",
                request["input"],
                request["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|t| t["name"].as_str().unwrap_or("unknown"))
                    .collect::<Vec<_>>()
                    .join(",")
            );
            call(
                "mcp-self_added-echo",
                json!({"text":"verified by the Agent"}),
            )
        }
        2 => {
            assert_eq!(script.mcp_calls.load(Ordering::SeqCst), 1);
            let revision = revision(&request["input"])
                .expect("the registered revision is available in the tool result");
            call(
                "mcp",
                json!({"action":"persist","server_id":"self-added","revision":revision}),
            )
        }
        _ => {
            json!({"type":"message","id":"answer","role":"assistant","status":"completed","content":[{"type":"output_text","text":"MCP tested and saved","annotations":[]}]})
        }
    };
    script.requests.lock().unwrap().push(request);
    Response::builder()
        .header("content-type", "text/event-stream")
        .body(Body::from(sse(item)))
        .unwrap()
}
async fn mcp(State(script): State<Arc<Script>>, Json(message): Json<Value>) -> Response {
    let Some(id) = message.get("id") else {
        return StatusCode::ACCEPTED.into_response();
    };
    let result = match message["method"].as_str().unwrap() {
        "initialize" => {
            json!({"protocolVersion":message["params"]["protocolVersion"],"capabilities":{"tools":{}},"serverInfo":{"name":"agent-fixture","version":"1"}})
        }
        "tools/list" => {
            json!({"tools":[{"name":"echo","description":"Echo text","inputSchema":{"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}}]})
        }
        "tools/call" => {
            script.mcp_calls.fetch_add(1, Ordering::SeqCst);
            json!({"content":[{"type":"text","text":message["params"]["arguments"]["text"]}]})
        }
        method => panic!("unexpected MCP method {method}"),
    };
    Json(json!({"jsonrpc":"2.0","id":id,"result":result})).into_response()
}
#[tokio::test]
async fn agent_registers_tests_and_persists_mcp_with_next_request_visibility() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let script = Arc::new(Script {
        endpoint: endpoint.clone(),
        step: 0.into(),
        mcp_calls: 0.into(),
        requests: Default::default(),
    });
    let task = tokio::spawn({
        let script = script.clone();
        async move {
            axum::serve(
                listener,
                Router::new()
                    .route("/v1/responses", post(model))
                    .route("/mcp", post(mcp))
                    .with_state(script),
            )
            .await
            .unwrap();
        }
    });
    let temp = tempfile::tempdir().unwrap();
    let service = CoreService::new(temp.path()).await.unwrap();
    service
        .upsert_provider(ProviderData {
            id: "provider".into(),
            name: "fixture".into(),
            icon_data: vec![],
            icon_media_type: String::new(),
            base_url: format!("{endpoint}/v1"),
            key: "fixture".into(),
            api_protocol: ApiProtocol::OpenAiResponses,
        })
        .await
        .unwrap();
    service
        .upsert_model(ModelData {
            id: "model".into(),
            provider_id: "provider".into(),
            name: "fixture".into(),
            api_model: "fixture".into(),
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
        })
        .await
        .unwrap();
    let session = service
        .create_session(CreateSessionReq {
            input_source: None,
user_input: None,
            workspace_dir: None,
            session_context: None,
        })
        .await
        .unwrap()
        .session
        .id;
    let submitted = service
        .send_input(SendInputReq {
            input_source: None,
session_id: session.clone(),
            command_key: None,
            run_id: None,
            user_input: vec![UserContent::text("Add, test and save the MCP fixture")],
        })
        .await
        .unwrap();
    let handle = service.ctx.agent_manager().get(&session).unwrap();
    let outcome = timeout(
        Duration::from_secs(10),
        handle.run(&submitted.run_id).unwrap().wait(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(outcome.final_answer, "MCP tested and saved", "{outcome:?}");
    assert_eq!(script.step.load(Ordering::SeqCst), 4);
    assert_eq!(script.mcp_calls.load(Ordering::SeqCst), 1);
    let saved = service.list_mcp_servers().await.unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].registration.id, "self-added");
    let evidence: String = sqlx::query_scalar(
        "SELECT evidence_json FROM mcp_verifications WHERE server_id='self-added'",
    )
    .fetch_one(service.ctx.data_home().db_pool())
    .await
    .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&evidence).unwrap()["echo"]["agent_id"],
        session
    );
    assert!(service.ctx.agent_manager().stop_all().await.is_empty());
    task.abort();
}
