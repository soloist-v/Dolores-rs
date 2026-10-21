#![cfg(unix)]

use dolores_server::{Server, ServerOptions};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;

#[tokio::test]
async fn environment_api_persists_explicit_defaults_and_broadcasts_only_invalidations() {
    let home = tempfile::tempdir().unwrap();
    let installation = home.path().join("runtime/bin");
    std::fs::create_dir_all(&installation).unwrap();
    for (name, body) in [
        ("node", "#!/bin/sh\nprintf 'v99.0.0\\n'\n"),
        ("npm", "#!/bin/sh\nexec node --version\n"),
        ("npx", "#!/bin/sh\nexec node --version\n"),
    ] {
        let path = installation.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut server = Server::start(ServerOptions {
        data_home: Some(home.path().join("data")),
        ..Default::default()
    })
    .await
    .unwrap();
    let client = reqwest::Client::new();
    let base = server.info.local_url.clone();
    let ws = base.replacen("http:", "ws:", 1) + "/api/events";
    let (mut a, _) = tokio_tungstenite::connect_async(&ws).await.unwrap();
    let (mut b, _) = tokio_tungstenite::connect_async(&ws).await.unwrap();
    let initial: Value = client
        .post(format!("{base}/api/list_node_environments"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(initial["items"], json!([]));
    assert!(initial["defaultId"].is_null());
    let response = client
        .post(format!("{base}/api/save_node_environment"))
        .json(&json!({"request": {"name": "Local Node", "path": installation.parent().unwrap()}}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 204);
    async fn changed(
        socket: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    ) -> Value {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while let Some(message) = socket.next().await {
                let tokio_tungstenite::tungstenite::Message::Text(text) = message.unwrap() else {
                    continue;
                };
                let event: Value = serde_json::from_str(&text).unwrap();
                if event["metadata"]["entityKind"] == "node_environments" {
                    return event;
                }
            }
            panic!("WebSocket closed before Node.js notification");
        })
        .await
        .unwrap()
    }
    let event_a = changed(&mut a).await;
    let event_b = changed(&mut b).await;
    assert_eq!(event_a["seq"], event_b["seq"]);
    assert!(event_a["metadata"].get("items").is_none());
    assert!(event_a["metadata"].get("path").is_none());
    assert!(event_a.get("payload").is_none());
    let saved: Value = client
        .post(format!("{base}/api/list_node_environments"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(saved["defaultId"].is_null());
    assert_eq!(saved["items"][0]["available"], true);
    assert_eq!(saved["items"][0]["version"], "v99.0.0");
    let id = saved["items"][0]["id"].clone();
    let bad = client
        .post(format!("{base}/api/set_default_node_environment"))
        .json(&json!({"request": {"id": "unknown"}}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 400);
    let selected = client
        .post(format!("{base}/api/set_default_node_environment"))
        .json(&json!({"request": {"id": id}}))
        .send()
        .await
        .unwrap();
    assert_eq!(selected.status(), 204);
    let persisted: Value = serde_json::from_slice(
        &std::fs::read(home.path().join("data/node-environments.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(persisted["defaultId"], id);
    let removed = client
        .post(format!("{base}/api/delete_node_environment"))
        .json(&json!({"request": {"id": id}}))
        .send()
        .await
        .unwrap();
    assert_eq!(removed.status(), 204);
    let final_state: Value = client
        .post(format!("{base}/api/list_node_environments"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(final_state["defaultId"].is_null());
    assert_eq!(final_state["items"], json!([]));
    assert!(installation.join("node").is_file());
    server.shutdown().await.unwrap();
}
