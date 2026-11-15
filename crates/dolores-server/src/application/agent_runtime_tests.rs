use super::*;
use axum::{Json, Router, body::Body, extract::State, response::Response, routing::post};
use dolores_core::agent::{EndIntent, StopReason, StopReceipt};
use dolores_infra::{
    domain::request::{CreateSessionReq, SendInputReq},
    model::{ApiProtocol, ModelCapabilities},
    session::SessionCreationCommand,
};
use rig_core::message::UserContent;
use serde_json::{Value, json};
use std::{convert::Infallible, sync::Mutex, time::Duration};
use tokio::{net::TcpListener, sync::Semaphore, time::timeout};

struct Provider {
    requests: Mutex<Vec<Value>>,
    entered: Semaphore,
}

fn response() -> String {
    let envelope = |output: Value, status: &str| json!({"id":"resp_1","object":"response","created_at":0,"model":"fixture","status":status,"output":output,"tools":[],"usage":{"input_tokens":5,"output_tokens":5,"total_tokens":10}});
    let message = json!({"type":"message","id":"msg_1","role":"assistant","status":"completed","content":[{"type":"output_text","text":"done","annotations":[]}]});
    vec![json!({"type":"response.created","response":envelope(json!([]),"in_progress"),"sequence_number":0}),
        json!({"type":"response.output_item.added","output_index":0,"item":message,"sequence_number":1}),
        json!({"type":"response.output_item.done","output_index":0,"item":message,"sequence_number":2}),
        json!({"type":"response.completed","response":envelope(json!([message]),"completed"),"sequence_number":3})]
        .into_iter().map(|event| format!("event: {}\ndata: {event}\n\n", event["type"].as_str().unwrap())).collect()
}

#[tokio::test]
async fn product_steering_is_durable_idempotent_and_fixed_run_stop_never_cancels_the_next_run() {
    async fn complete(
        State(provider): State<Arc<Provider>>,
        Json(request): Json<Value>,
    ) -> Response {
        let count = {
            let mut requests = provider.requests.lock().unwrap();
            requests.push(request);
            requests.len()
        };
        provider.entered.add_permits(1);
        let body = if count == 1 || count == 3 {
            Body::from_stream(futures_util::stream::pending::<
                std::result::Result<String, Infallible>,
            >())
        } else {
            Body::from(response())
        };
        Response::builder()
            .header("content-type", "text/event-stream")
            .body(body)
            .unwrap()
    }
    let provider = Arc::new(Provider {
        requests: Default::default(),
        entered: Semaphore::new(0),
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let mock = tokio::spawn({
        let provider = provider.clone();
        async move {
            axum::serve(
                listener,
                Router::new()
                    .route("/v1/responses", post(complete))
                    .with_state(provider),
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
            base_url: url,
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
    let initial = || CreateSessionReq {
        input_source: None,
user_input: Some(vec![UserContent::text("first task")]),
        workspace_dir: None,
        session_context: None,
    };
    let command = || SessionCreationCommand {
        execution: None,
key: "initial-command".into(),
        fingerprint: "same-creation-request".into(),
    };
    let summary = service
        .create_session_bound(initial(), Some(command()))
        .await
        .unwrap();
    let session_id = &summary.session.id;
    timeout(Duration::from_secs(5), provider.entered.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    let original = service
        .input_receipt(session_id, "initial-command")
        .await
        .unwrap()
        .unwrap();
    let receipt = timeout(
        Duration::from_secs(2),
        service.send_input(SendInputReq {
            input_source: None,
session_id: session_id.clone(),
            command_key: Some("steering-command".into()),
            run_id: Some(original.run_id.clone()),
            user_input: vec![UserContent::text("correction while running")],
        }),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(receipt.run_id, original.run_id);
    let handle = service.ctx.agent_manager().get(session_id).unwrap();
    let run = handle.run(&receipt.run_id).unwrap();
    assert_eq!(
        timeout(Duration::from_secs(5), run.wait())
            .await
            .unwrap()
            .unwrap()
            .intent,
        EndIntent::Completed
    );
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    let second = requests[1].to_string();
    assert!(second.contains("first task") && second.contains("correction while running"));
    drop(requests);
    assert_eq!(
        service
            .create_session_bound(initial(), Some(command()))
            .await
            .unwrap()
            .session
            .id,
        *session_id
    );
    assert_eq!(provider.requests.lock().unwrap().len(), 2);
    let resolved = service
        .resolve_input(None, "initial-command")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resolved["sessionId"], session_id.as_str());
    assert_eq!(resolved["status"], "applied");
    let next = service
        .send_input(SendInputReq {
            input_source: None,
session_id: session_id.clone(),
            command_key: Some("next".into()),
            run_id: None,
            user_input: vec![UserContent::text("next task")],
        })
        .await
        .unwrap();
    timeout(Duration::from_secs(5), async {
        while provider.requests.lock().unwrap().len() < 3 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_ne!(next.run_id, original.run_id);
    assert_eq!(
        service.interrupt_run(session_id, &original.run_id).unwrap(),
        StopReceipt::AlreadyFinished
    );
    // Context reload cannot occupy a control mailbox and prevent stopping.
    assert!(
        timeout(Duration::from_secs(2), handle.reload_context())
            .await
            .unwrap()
            .is_err()
    );
    assert_eq!(
        service.interrupt_run(session_id, &next.run_id).unwrap(),
        StopReceipt::AcceptedLocal
    );
    assert_eq!(
        timeout(
            Duration::from_secs(5),
            handle.run(&next.run_id).unwrap().wait()
        )
        .await
        .unwrap()
        .unwrap()
        .intent,
        EndIntent::Interrupted(StopReason::User)
    );
    service.shutdown().await.unwrap();
    mock.abort();
    let _ = mock.await;
}
