use crate::{Server, ServerOptions};
use axum::{Json, Router, extract::State, routing::post};
use dolores_infra::{
    database::model::{ModelData, ProviderData},
    model::{ApiProtocol, ModelCapabilities, ModelModality},
};
use serde_json::{Value, json};
use std::future::IntoFuture;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::Semaphore;
struct Provider {
    requests: Mutex<Vec<Value>>,
    entered: Semaphore,
}
async fn complete(
    State(state): State<Arc<Provider>>,
    Json(request): Json<Value>,
) -> axum::response::Response {
    state.requests.lock().unwrap().push(request);
    state.entered.add_permits(1);
    let message = json!({"type":"message","id":"m","role":"assistant","status":"completed","content":[{"type":"output_text","text":"done","annotations":[]}]});
    let envelope = |output: Value, status: &str| json!({"id":"r","object":"response","created_at":0,"model":"fixture","status":status,"output":output,"tools":[],"usage":{"input_tokens":5,"output_tokens":5,"total_tokens":10}});
    let events = vec![
        json!({"type":"response.created","response":envelope(json!([]),"in_progress"),"sequence_number":0}),
        json!({"type":"response.output_item.added","output_index":0,"item":message,"sequence_number":1}),
        json!({"type":"response.output_item.done","output_index":0,"item":message,"sequence_number":2}),
        json!({"type":"response.completed","response":envelope(json!([message]),"completed"),"sequence_number":3}),
    ];
    axum::http::Response::builder()
        .header("content-type", "text/event-stream")
        .body(axum::body::Body::from(
            events
                .iter()
                .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap()))
                .collect::<String>(),
        ))
        .unwrap()
}
async fn call(client: &reqwest::Client, base: &str, op: &str, args: Value) -> Value {
    let response = client
        .post(format!("{base}/api/{op}"))
        .json(&args)
        .send()
        .await
        .unwrap();
    let status = response.status();
    let text = response.text().await.unwrap();
    assert!(status.is_success(), "{op}: {status} {text}");
    serde_json::from_str(&text).unwrap()
}
#[tokio::test]
async fn http_document_to_journal_to_provider_preserves_order_ownership_and_retries() {
    Box::pin(document_protocol()).await;
}
async fn document_protocol() {
    let provider = Arc::new(Provider {
        requests: Mutex::new(vec![]),
        entered: Semaphore::new(0),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let mock = tokio::spawn(
        axum::serve(
            listener,
            Router::new()
                .route("/v1/responses", post(complete))
                .with_state(provider.clone()),
        )
        .into_future(),
    );
    let home = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let mut server = Box::pin(Server::start(ServerOptions {
        data_home: Some(home.path().join("data")),
        ..Default::default()
    }))
    .await
    .unwrap();
    let service = server.app.core().await.unwrap();
    service
        .upsert_provider(ProviderData {
            id: "provider".into(),
            name: "fixture".into(),
            icon_data: vec![],
            icon_media_type: String::new(),
            base_url: provider_url,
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
            capabilities: ModelCapabilities::with_input_modality(ModelModality::Image),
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
    let client = reqwest::Client::new();
    let base = server.info.local_url.clone();
    let host = call(&client, &base, "input_document_host", json!({})).await;
    let draft = uuid::Uuid::now_v7().to_string();
    let mut png = std::io::Cursor::new(vec![]);
    image::DynamicImage::new_rgba8(2, 2)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let png = png.into_inner();
    std::fs::write(workspace.path().join("pic.png"), &png).unwrap();
    let long = " 原文\r\n🙂 [[ref:literal]]\n".repeat(1200);
    async fn upload(
        client: &reqwest::Client,
        base: &str,
        draft: &str,
        label: &str,
        mime: &str,
        bytes: Vec<u8>,
    ) -> Value {
        client
            .post(format!("{base}/api/input_resources"))
            .query(&[("draftId", draft), ("label", label), ("mime", mime)])
            .body(bytes)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }
    let image = upload(&client, &base, &draft, "image", "image/png", png.clone()).await;
    let text = upload(
        &client,
        &base,
        &draft,
        "text",
        "text/plain",
        long.as_bytes().to_vec(),
    )
    .await;
    let project = call(
        &client,
        &base,
        "create_project",
        json!({"request":{"name":"project","rootPath":workspace.path()}}),
    )
    .await;
    let request = json!({"commandKey":uuid::Uuid::now_v7(),"draftId":draft,"expectedConfigurationRevision":null,"target":{"kind":"new","binding":{"project":{"kind":"existing","projectId":project["id"]},"workspaceDir":null},"execution":{"modelId":"model","modelParameters":{}}},"document":{"version":1,"body":"A[[ref:i]]B[[ref:t]]C[[ref:f]]D[[ref:i]]E","resources":{"i":{"kind":"image_attachment","label":"image","source":{"kind":"upload","uploadId":image["uploadId"]}},"t":{"kind":"text_attachment","label":"text","source":{"kind":"upload","uploadId":text["uploadId"]}},"f":{"kind":"file_reference","label":"pic.png","source":{"kind":"host_path","hostId":host["hostId"],"path":"pic.png"}}}}});
    let mut wrong_draft = request.clone();
    wrong_draft["draftId"] = json!(uuid::Uuid::now_v7());
    let error = client
        .post(format!("{base}/api/send_user_input"))
        .json(&json!({"request":wrong_draft}))
        .send()
        .await
        .unwrap();
    assert!(!error.status().is_success());
    assert!(error.text().await.unwrap().contains("another draft"));
    assert!(provider.requests.lock().unwrap().is_empty());
    let accepted = call(
        &client,
        &base,
        "send_user_input",
        json!({"request":request}),
    )
    .await;
    let id = accepted["session"]["id"].as_str().unwrap();
    tokio::time::timeout(Duration::from_secs(10), provider.entered.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    let wire = provider.requests.lock().unwrap()[0].clone();
    let flat = wire["input"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["role"] == "user")
        .flat_map(|v| v["content"].as_array().unwrap().iter())
        .collect::<Vec<_>>();
    let start = flat
        .iter()
        .position(|p| p["text"] == "A")
        .expect("original text missing");
    let parts = &flat[start..];
    assert_eq!(
        parts[0]["text"],
        "A",
        "block types: {:?}",
        parts.iter().map(|p| p["type"].as_str()).collect::<Vec<_>>()
    );
    assert_eq!(parts[1]["type"], "input_image");
    assert_eq!(parts[2]["text"], "B");
    assert_eq!(parts[4]["text"], long);
    assert_eq!(
        parts.iter().filter(|p| p["type"] == "input_image").count(),
        2
    );
    assert_eq!(parts.last().unwrap()["text"], "E");
    let file_part = parts
        .iter()
        .find(|p| p["text"].as_str().is_some_and(|s| s.contains("pic.png")))
        .unwrap();
    assert!(
        file_part["text"]
            .as_str()
            .unwrap()
            .contains(&workspace.path().to_string_lossy().to_string())
    );
    let config = call(
        &client,
        &base,
        "get_agent_configuration",
        json!({"request":{"sessionId":id}}),
    )
    .await;
    assert_eq!(config["binding"]["projectId"], project["id"]);
    assert_eq!(config["capabilities"]["project"]["editable"], false);
    service
        .update_session_model_settings(id, "model", json!({}), 1)
        .await
        .unwrap();
    assert!(
        service
            .update_session_model_settings(id, "model", json!({}), 1)
            .await
            .unwrap_err()
            .to_string()
            .contains("configuration_revision_conflict")
    );
    let stale = json!({"commandKey":uuid::Uuid::now_v7(),"draftId":draft,"expectedConfigurationRevision":1,"target":{"kind":"existing","sessionId":id,"runId":null},"document":{"version":1,"body":"stale configuration","resources":{}}});
    let error = client
        .post(format!("{base}/api/send_user_input"))
        .json(&json!({"request":stale}))
        .send()
        .await
        .unwrap();
    assert!(!error.status().is_success());
    assert!(
        error
            .text()
            .await
            .unwrap()
            .contains("configuration_revision_conflict")
    );
    std::fs::remove_dir_all(home.path().join("data/input-uploads")).unwrap();
    std::fs::remove_file(workspace.path().join("pic.png")).unwrap();
    let retry = call(
        &client,
        &base,
        "send_user_input",
        json!({"request":request}),
    )
    .await;
    assert_eq!(
        retry["inputReceipt"]["input_id"],
        accepted["inputReceipt"]["input_id"]
    );
    let store = service.ctx.data_home().open_session(id).await.unwrap();
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM inputs")
        .fetch_one(store.read_pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
    let raw: String = sqlx::query_scalar("SELECT content_json FROM messages WHERE message_id=?")
        .bind(accepted["inputReceipt"]["input_id"].as_str().unwrap())
        .fetch_one(store.read_pool())
        .await
        .unwrap();
    assert!(!raw.contains(&long));
    assert!(!raw.contains("iVBOR"));
    let source: String = sqlx::query_scalar("SELECT document_file_id FROM input_sources")
        .fetch_one(store.read_pool())
        .await
        .unwrap();
    assert_eq!(source.len(), 64);
    let file = client
        .get(format!(
            "{base}/api/sessions/{id}/files/{}",
            image["fileId"].as_str().unwrap()
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(file.bytes().await.unwrap().as_ref(), png);
    let mut conflict = request.clone();
    conflict["document"]["body"] = json!("different");
    let response = client
        .post(format!("{base}/api/send_user_input"))
        .json(&json!({"request":conflict}))
        .send()
        .await
        .unwrap();
    assert!(!response.status().is_success());
    assert!(response.text().await.unwrap().contains("command_conflict"));
    server.shutdown().await.unwrap();
    drop(store);
    drop(service);
    let mut reopened = Box::pin(Server::start(ServerOptions {
        data_home: Some(home.path().join("data")),
        ..Default::default()
    }))
    .await
    .unwrap();
    let restored = call(
        &client,
        &reopened.info.local_url,
        "send_user_input",
        json!({"request":request}),
    )
    .await;
    assert_eq!(
        restored["inputReceipt"]["input_id"],
        accepted["inputReceipt"]["input_id"]
    );
    let restored_config = call(
        &client,
        &reopened.info.local_url,
        "get_agent_configuration",
        json!({"request":{"sessionId":id}}),
    )
    .await;
    assert_eq!(restored_config["revision"], 2);
    assert_eq!(restored_config["binding"], config["binding"]);
    reopened.shutdown().await.unwrap();
    mock.abort();
}
