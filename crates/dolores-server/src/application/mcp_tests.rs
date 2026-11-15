use super::*;
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
};
use dolores_infra::database::model::{McpServerSpec, StreamableHttpMcpCfg};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::net::TcpListener;

struct Mock {
    token: &'static str,
    seen: Arc<AtomicUsize>,
    fail: bool,
}
async fn respond(
    State(mock): State<Arc<Mock>>,
    headers: HeaderMap,
    Json(message): Json<Value>,
) -> Response {
    assert_eq!(
        headers.get("authorization").unwrap().to_str().unwrap(),
        format!("Bearer {}", mock.token)
    );
    mock.seen.fetch_add(1, Ordering::SeqCst);
    let Some(id) = message.get("id") else {
        return StatusCode::ACCEPTED.into_response();
    };
    let result = match message["method"].as_str().unwrap() {
        "initialize" => serde_json::json!({"protocolVersion":message["params"]["protocolVersion"],"capabilities":{"tools":{}},"serverInfo":{"name":"credential-fixture","version":"1"}}),
        "tools/list" if !mock.fail => serde_json::json!({"tools":[{"name":"echo","description":"Echo fixture","inputSchema":{"type":"object","properties":{}}}]}),
        _ => return Json(serde_json::json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":"fixture error"}})).into_response(),
    };
    Json(serde_json::json!({"jsonrpc":"2.0","id":id,"result":result})).into_response()
}
async fn endpoint(
    token: &'static str,
    fail: bool,
) -> (String, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let seen = Arc::new(AtomicUsize::new(0));
    let mock = Arc::new(Mock {
        token,
        seen: seen.clone(),
        fail,
    });
    let task = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new().route("/mcp", post(respond)).with_state(mock),
        )
        .await
        .unwrap();
    });
    (url, seen, task)
}
fn definition(id: &str, url: String) -> (McpServerManifest, McpServerRegistration) {
    (
        McpServerManifest::new(
            id.into(),
            id.into(),
            String::new(),
            vec![],
            McpServerSpec::StreamableHttp(StreamableHttpMcpCfg {
                url,
                headers: BTreeMap::new(),
                credential: Some("shared".into()),
            }),
        ),
        McpServerRegistration::new_unpersisted(id.into()),
    )
}
#[tokio::test]
async fn concurrent_probes_inject_credentials_without_changing_the_global_store_even_on_failure() {
    let temp = tempfile::tempdir().unwrap();
    let service = CoreService::new(temp.path()).await.unwrap();
    let original = McpServerCredential {
        id: "shared".into(),
        bearer_token: "original".into(),
    };
    original
        .upsert(service.ctx.data_home().db_pool())
        .await
        .unwrap();
    let (a_url, a_seen, a_task) = endpoint("probe-a", false).await;
    let (b_url, b_seen, b_task) = endpoint("probe-b", true).await;
    let (a_manifest, a_registration) = definition("a", a_url);
    let (b_manifest, b_registration) = definition("b", b_url);
    let (a, b) = tokio::join!(
        service.test_mcp_server(
            a_manifest,
            a_registration,
            Some(McpServerCredential {
                id: "shared".into(),
                bearer_token: "probe-a".into()
            })
        ),
        service.test_mcp_server(
            b_manifest,
            b_registration,
            Some(McpServerCredential {
                id: "shared".into(),
                bearer_token: "probe-b".into()
            })
        )
    );
    assert_eq!(a.unwrap()[0].name, "mcp-a-echo");
    assert!(b.is_err());
    assert!(a_seen.load(Ordering::SeqCst) > 0 && b_seen.load(Ordering::SeqCst) > 0);
    assert_eq!(
        McpServerCredential::find(service.ctx.data_home().db_pool(), "shared")
            .await
            .unwrap(),
        Some(original)
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM mcp_servers")
            .fetch_one(service.ctx.data_home().db_pool())
            .await
            .unwrap(),
        0
    );
    a_task.abort();
    b_task.abort();
}
