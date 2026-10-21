use dolores_server::{Server, ServerOptions, WebAsset};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::time::Duration;
use tokio_tungstenite::{connect_async, tungstenite::Message};

async fn receive(
    socket: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    kind: &str,
) -> Value {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match socket.next().await.unwrap().unwrap() {
                Message::Text(text) => {
                    let value: Value = serde_json::from_str(&text).unwrap();
                    if value["type"] == kind {
                        return value;
                    }
                }
                _ => {}
            }
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn ready_broadcast_query_reconnect_and_shutdown() {
    let home = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    static ASSETS: &[WebAsset] = &[WebAsset {
        path: "index.html",
        content_type: "text/html",
        bytes: b"<html>Dolores</html>",
    }];
    let mut server = Server::start(ServerOptions {
        data_home: Some(home.path().to_path_buf()),
        assets: ASSETS,
        ..Default::default()
    })
    .await
    .unwrap();
    let client = reqwest::Client::new();
    let base = server.info.local_url.clone();
    assert_eq!(
        client
            .get(&base)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        "<html>Dolores</html>"
    );
    assert_eq!(
        client
            .get(format!("{base}/api/missing"))
            .send()
            .await
            .unwrap()
            .status(),
        405
    );
    let ws = base.replacen("http:", "ws:", 1) + "/api/events";
    let (mut a, _) = connect_async(&ws).await.unwrap();
    let (mut b, _) = connect_async(&ws).await.unwrap();
    let ready_a = receive(&mut a, "ready").await;
    let ready_b = receive(&mut b, "ready").await;
    assert_eq!(ready_a["epoch"], ready_b["epoch"]);
    let runtime: Value = client
        .post(format!("{base}/api/get_tool_runtime_state"))
        .json(&json!({"sessionId":"no-agent"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        runtime.is_null(),
        "read-only runtime query must not create an agent"
    );
    dolores_infra::events::notify::service_notify(
        dolores_infra::events::notify::ServiceNotification::DataChanged(
            dolores_infra::events::event::DataChangedEvent::ToolRuntime {
                runtime_id: "root-runtime".into(),
                scope_id: Some("session-1".into()),
                revision: 7,
            },
        ),
    );
    async fn tool_event(
        socket: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        kind: &str,
    ) -> Value {
        loop {
            let event = receive(socket, "changed").await;
            if event["metadata"]["entityKind"] == kind {
                return event;
            }
        }
    }
    let (changed_a, changed_b) = tokio::join!(
        tool_event(&mut a, "tool_runtime"),
        tool_event(&mut b, "tool_runtime")
    );
    assert_eq!(changed_a["seq"], changed_b["seq"]);
    assert_eq!(changed_a["metadata"]["entityId"], "root-runtime:7");
    assert!(changed_a.get("payload").is_none());
    assert!(changed_a["metadata"].get("resources").is_none());
    dolores_infra::events::notify::service_notify(
        dolores_infra::events::notify::ServiceNotification::DataChanged(
            dolores_infra::events::event::DataChangedEvent::ToolInvocation {
                session_id: "session-1".into(),
                run_id: "run-1".into(),
                invocation_id: "fixed-invocation".into(),
            },
        ),
    );
    let (outcome_a, outcome_b) = tokio::join!(
        tool_event(&mut a, "tool_invocation"),
        tool_event(&mut b, "tool_invocation")
    );
    assert_eq!(outcome_a["seq"], outcome_b["seq"]);
    assert_eq!(outcome_a["metadata"]["entityId"], "fixed-invocation");
    assert_eq!(outcome_a["metadata"]["sessionId"], "session-1");
    assert!(outcome_a.get("payload").is_none());
    assert!(outcome_a["metadata"].get("result").is_none());
    let projects: Value = client
        .post(format!("{base}/api/list_projects"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(projects.is_array());
    let result=client.post(format!("{base}/api/create_project")).json(&json!({"request":{"name":"HTTP project","rootPath":workspace.path().to_str().unwrap()}})).send().await.unwrap();
    assert!(
        result.status().is_success(),
        "{}",
        result.text().await.unwrap()
    );
    let project: Value = result.json().await.unwrap();
    async fn list_event(
        socket: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    ) -> Value {
        loop {
            let event = receive(socket, "changed").await;
            if event["metadata"]["entityKind"] == "session_list" {
                return event;
            }
        }
    }
    let changed_a = list_event(&mut a).await;
    let changed_b = list_event(&mut b).await;
    assert_eq!(changed_a["seq"], changed_b["seq"]);
    assert!(changed_a.get("payload").is_none());
    assert!(changed_a.get("content").is_none());
    assert!(changed_a["metadata"].get("items").is_none());
    let projects: Value = client
        .post(format!("{base}/api/list_projects"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        projects
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == project["id"])
    );
    // Rich transient content is fetched separately, never carried in WS frames.
    dolores_infra::events::notify::service_notify(
        dolores_infra::events::notify::ServiceNotification::agent_completion_error(
            "session-1",
            2,
            "model error".into(),
        ),
    );
    let event = loop {
        let event = receive(&mut a, "changed").await;
        if event["topic"] == "sidecar://agent-completion-error" {
            break event;
        }
    };
    assert!(event["metadata"].is_null());
    assert!(event.get("error").is_none());
    let snapshot: Value = client
        .post(format!("{base}/api/event_state"))
        .json(&json!({"topic":event["topic"],"key":event["key"]}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        snapshot["error"]["message"]
            .as_str()
            .unwrap()
            .contains("model error")
    );
    dolores_infra::events::notify::service_notify(
        dolores_infra::events::notify::ServiceNotification::AgentRunStateChanged {
            session_id: "session-1".into(),
            run_id: "new-run".into(),
            state: dolores_infra::agent::AgentRunState::Running,
        },
    );
    loop {
        if receive(&mut a, "changed").await["topic"] == "sidecar://agent-run-state" {
            break;
        }
    }
    let cleared = client
        .post(format!("{base}/api/event_state"))
        .json(&json!({"topic":event["topic"],"key":event["key"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(cleared.status(), 200);
    assert!(cleared.json::<Value>().await.unwrap().is_null());
    let _ = a.close(None).await;
    let (mut reconnected, _) = connect_async(&ws).await.unwrap();
    assert_eq!(
        receive(&mut reconnected, "ready").await["epoch"],
        ready_a["epoch"]
    );
    let snapshots: Value = client
        .post(format!("{base}/api/event_states"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        snapshots
            .as_array()
            .unwrap()
            .iter()
            .any(|state| state["topic"] == "sidecar://agent-run-state")
    );
    // Invalid requests and desktop-only commands stay outside the business surface.
    assert_eq!(
        client
            .post(format!("{base}/api/create_project"))
            .json(&json!({"request":{}}))
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    assert_eq!(
        client
            .post(format!("{base}/api/open_session_workspace"))
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    server.shutdown().await.unwrap();
    assert!(client.get(&base).send().await.is_err());
    tokio::time::timeout(Duration::from_secs(2), async {
        while let Some(Ok(message)) = b.next().await {
            if matches!(message, Message::Close(_)) {
                break;
            }
        }
    })
    .await
    .unwrap();
}
