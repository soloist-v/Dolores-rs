use dolores_browser::{Browser, Capability, ClientMessage, Hello, HostMessage, PROTOCOL_VERSION};
use dolores_browser_mcp::{
    config::{Discovery, write_json},
    http,
    mcp::BrowserMcp,
    runtime::BrowserRuntime,
};
use futures_util::{SinkExt, StreamExt};
use rmcp::{
    ServiceExt,
    model::CallToolRequestParams,
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc, time::Duration};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn authenticated_mcp_browser_rpc_and_broadcast() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = Arc::new(BrowserRuntime::default());
    let token = "private-integration-test-token-1234567890";
    let cancellation = CancellationToken::new();
    let router = http::router(
        BrowserMcp::new(runtime.clone(), BTreeSet::from(["all".into()])),
        token.into(),
        cancellation.clone(),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await });
    let base = format!("http://{address}");
    let discovery = Discovery {
        protocol: PROTOCOL_VERSION,
        http_url: base.clone(),
        ws_url: format!("ws://{address}/bridge"),
        token: token.into(),
        pid: std::process::id(),
    };
    write_json(&directory.path().join("runtime.json"), &discovery).unwrap();
    let client = reqwest::Client::new();
    assert_eq!(
        client
            .get(format!("{base}/connections"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        client
            .get(format!("{base}/connections"))
            .bearer_auth(token)
            .header("Origin", "https://page.example")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let socket = |path: &str| {
        let mut request = format!("ws://{address}/{path}")
            .into_client_request()
            .unwrap();
        request
            .headers_mut()
            .insert("authorization", format!("Bearer {token}").parse().unwrap());
        request
    };
    // Subscribe both clients before fetching initial state.
    let (mut first, _) = connect_async(socket("events")).await.unwrap();
    let (mut second, _) = connect_async(socket("events")).await.unwrap();
    assert!(runtime.connections().await.is_empty());
    let (mut browser, _) = connect_async(socket("bridge")).await.unwrap();
    let hello = Hello {
        protocol: PROTOCOL_VERSION,
        instance_id: "test-instance".into(),
        browser: Browser::Chrome,
        extension_id: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        version: "0.1.0".into(),
        capabilities: BTreeSet::from([Capability::Dom, Capability::Tabs]),
    };
    browser
        .send(Message::Text(
            serde_json::to_string(&ClientMessage::Hello { hello })
                .unwrap()
                .into(),
        ))
        .await
        .unwrap();
    let welcome: HostMessage =
        serde_json::from_str(browser.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    let HostMessage::Welcome { connection_id, .. } = welcome else {
        panic!("expected welcome")
    };
    for socket in [&mut first, &mut second] {
        let event: Value = serde_json::from_str(
            tokio::time::timeout(Duration::from_secs(2), socket.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap()
                .to_text()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(event["entity"], "connections");
        assert!(event.get("value").is_none());
        assert!(event.get("hello").is_none());
    }
    let transport = StreamableHttpClientTransport::from_config(
        StreamableHttpClientTransportConfig::with_uri(format!("{base}/mcp")).auth_header(token),
    );
    let mcp = ().serve(transport).await.unwrap();
    let definitions = mcp.list_all_tools().await.unwrap();
    assert!(definitions.len() > 24);
    assert!(
        definitions
            .iter()
            .any(|tool| tool.name == "browser_snapshot")
    );
    let call = {
        let peer = mcp.peer().clone();
        let id = connection_id.clone();
        tokio::spawn(async move {
            peer.call_tool(
                CallToolRequestParams::new("browser_snapshot").with_arguments(
                    json!({"connection":id,"tabId":"42"})
                        .as_object()
                        .unwrap()
                        .clone(),
                ),
            )
            .await
            .unwrap()
        })
    };
    let command: HostMessage =
        serde_json::from_str(browser.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    let HostMessage::Execute { invocation } = command else {
        panic!("expected browser command")
    };
    assert_eq!(invocation.target.unwrap().tab_id, "42");
    browser
        .send(Message::Text(
            serde_json::to_string(&ClientMessage::Result {
                id: invocation.id,
                value: json!({"nodes":[],"documentId":"fixture"}),
                error: None,
            })
            .unwrap()
            .into(),
        ))
        .await
        .unwrap();
    let response = call.await.unwrap();
    assert_eq!(
        response.structured_content.unwrap()["documentId"],
        "fixture"
    );
    browser
        .send(Message::Text(
            serde_json::to_string(&ClientMessage::Changed {
                revision: 1,
                entity: "document".into(),
                tab_id: Some("42".into()),
            })
            .unwrap()
            .into(),
        ))
        .await
        .unwrap();
    for socket in [&mut first, &mut second] {
        let event: Value = serde_json::from_str(
            tokio::time::timeout(Duration::from_secs(2), socket.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap()
                .to_text()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(event["tabId"], "42");
        assert!(event.get("nodes").is_none());
    }
    browser.close(None).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while !runtime.connections().await.is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let _ = mcp.cancel().await;
    cancellation.cancel();
    server.abort();
}
