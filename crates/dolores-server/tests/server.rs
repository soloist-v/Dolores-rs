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
    dolores_infra::events::notify::service_notify(
        dolores_infra::events::notify::ServiceNotification::DataChanged(
            dolores_infra::events::event::DataChangedEvent::Browser {
                root_session_id: "browser-root".into(),
            },
        ),
    );
    let (browser_a, browser_b) =
        tokio::join!(tool_event(&mut a, "browser"), tool_event(&mut b, "browser"));
    assert_eq!(browser_a["seq"], browser_b["seq"]);
    assert_eq!(browser_a["metadata"]["sessionId"], "browser-root");
    assert!(browser_a.get("payload").is_none());
    assert!(browser_a["metadata"].get("pageCount").is_none());
    assert!(browser_a["metadata"].get("tabs").is_none());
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

#[tokio::test]
async fn conversation_archive_and_frozen_resources_survive_an_http_import_without_an_agent() {
    use dolores_infra::{
        database::model::{
            AgentKind, ConversationData, DEFAULT_PROJECT_ID, SessionData, SessionStatus, Table,
            WorkspaceKind,
        },
        storage::DataHome,
        storage::conversation::snapshots::{self, ToolBinding},
        tools::{ToolIcon, ToolOrigin, ToolSchema},
    };
    use rig_core::message::{
        AssistantContent, AssistantMessage, Message, ToolCall, ToolFunction, ToolName,
    };
    let home = tempfile::tempdir().unwrap();
    let data = DataHome::open(home.path()).await.unwrap();
    let store = data.create_session().await.unwrap();
    let id = store.session_id().to_owned();
    let now = chrono::Utc::now();
    SessionData {
        id: id.clone(),
        name: "archive source".into(),
        agent_kind: AgentKind::Main,
        parent_id: None,
        current_model_id: None,
        project_id: DEFAULT_PROJECT_ID.into(),
        workspace_path: home.path().join("workspace").to_string_lossy().into_owned(),
        workspace_kind: WorkspaceKind::Managed,
        session_dir: store.root().to_string_lossy().into_owned(),
        status: SessionStatus::Ready,
        extra_data: Default::default(),
        conversation_path: store.conversation_db().to_string_lossy().into_owned(),
        latest_usage_json: None,
        created_at: now,
        updated_at: now,
    }
    .upsert(data.db_pool())
    .await
    .unwrap();
    let icon = b"<svg xmlns='http://www.w3.org/2000/svg'><circle r='4'/></svg>";
    snapshots::freeze(
        store.conversation_pool(),
        "request",
        vec![ToolBinding {
            wire_name: "inspect".into(),
            origin: ToolOrigin::BuiltIn {
                tool_name: "inspect".into(),
            },
            schema: ToolSchema {
                name: "inspect".into(),
                description: "test".into(),
                parameters: json!({}),
                strict: None,
            },
            emoji: "A".into(),
            icons: vec![ToolIcon {
                src: format!("data:image/svg+xml,{}", std::str::from_utf8(icon).unwrap()),
                mime_type: Some("image/svg+xml".into()),
                sizes: None,
                theme: None,
            }],
            execution_site: "client".into(),
        }],
    )
    .await
    .unwrap();
    let call = ToolCall::from_wire(
        "call",
        ToolFunction::new(ToolName::new("inspect").unwrap(), json!({})),
    );
    ConversationData::from_message(
        now,
        0,
        "run",
        Message::Assistant(AssistantMessage::new(vec![AssistantContent::ToolCall(
            call,
        )])),
        None,
        false,
        Some(json!({"protocol":{"request_id":"request"}})),
    )
    .append_import(store.conversation_pool())
    .await
    .unwrap();
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a6XkAAAAASUVORK5CYII=";
    ConversationData::from_message(
        now,
        0,
        "run",
        Message::User {
            content: vec![rig_core::message::UserContent::image_base64(
                png,
                Some(rig_core::message::ImageMediaType::PNG),
                None,
            )],
        },
        None,
        false,
        None,
    )
    .append_import(store.conversation_pool())
    .await
    .unwrap();
    use dolores_infra::storage::conversation::file_changes::{self, MutationIdentity};
    file_changes::prepare(store.conversation_pool(), &MutationIdentity {
        mutation_id: "recorded-edit".into(), scope_id: "file-task".into(), run_id: "file-task".into(),
        agent_id: id.clone(), invocation_id: "invocation".into(), tool_name: "edit_file".into(), path: "src/a.rs".into(),
    }, Some("before\n"), "after\n").await.unwrap();
    file_changes::settle(store.conversation_pool(), "recorded-edit", true).await.unwrap();
    store.close_pools().await;
    data.db_pool().close().await;
    drop(data);
    let mut server = Server::start(ServerOptions {
        data_home: Some(home.path().to_owned()),
        ..Default::default()
    })
    .await
    .unwrap();
    let base = &server.info.local_url;
    let client = reqwest::Client::new();
    let changes: Value = client.post(format!("{base}/api/file_changes"))
        .json(&json!({"sessionId":id,"runIds":["file-task"]})).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(changes[0]["files"][0]["path"], "src/a.rs");
    assert_eq!(changes[0]["additions"], 1);
    let diff: Value = client.post(format!("{base}/api/file_change_diff"))
        .json(&json!({"sessionId":id,"runId":"file-task","path":"src/a.rs"})).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert!(diff["patch"].as_str().unwrap().contains("-before\n+after\n"));
    let page: Value = client
        .post(format!("{base}/api/load_session_timeline"))
        .json(&json!({"sessionId":id}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let future=client.post(format!("{base}/api/load_session_timeline")).json(&json!({"sessionId":id,"minimum":{"generation":page["snapshot"]["generation"],"commitSeq":page["snapshot"]["asOfCommit"].as_i64().unwrap()+1}})).send().await.unwrap();
    assert_eq!(future.status(), 400);
    assert!(future.text().await.unwrap().contains("resync_required"));
    let photo = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["role"] == "user")
        .unwrap();
    let photo_url = photo["metadata"]["input"][0]["data"]["value"]
        .as_str()
        .unwrap();
    assert!(photo_url.starts_with(&format!("/api/sessions/{id}/files/")));
    assert!(!page.to_string().contains("file://"));
    assert!(!page.to_string().contains(png));
    let photo_response = client
        .get(format!("{base}{photo_url}"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(photo_response.headers()["content-type"], "image/png");
    assert!(!photo_response.bytes().await.unwrap().is_empty());
    let presentation = &page["items"][0]["toolPresentation"];
    assert_eq!(presentation["emoji"], "A");
    let icon_url = presentation["icons"][0]["src"].as_str().unwrap();
    let loaded = client
        .get(format!("{base}{icon_url}"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(loaded.headers()["content-type"], "image/svg+xml");
    assert_eq!(loaded.bytes().await.unwrap().as_ref(), icon);
    let archive = client
        .get(format!("{base}/api/sessions/{id}/archive"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert!(archive.starts_with(b"PK\x03\x04"));
    let url = format!("{base}/api/conversation_archive?commandKey=import-test&name=Imported");
    let imported: Value = client
        .post(&url)
        .body(archive.clone())
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let again: Value = client
        .post(&url)
        .body(archive)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(again, imported);
    let new_id = imported["sessionId"].as_str().unwrap();
    assert_ne!(new_id, id);
    let imported_diff: Value = client.post(format!("{base}/api/file_change_diff"))
        .json(&json!({"sessionId":new_id,"runId":"file-task","path":"src/a.rs"})).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(imported_diff, diff);
    let imported_page: Value = client
        .post(format!("{base}/api/load_session_timeline"))
        .json(&json!({"sessionId":new_id}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_ne!(
        page["snapshot"]["generation"],
        imported_page["snapshot"]["generation"]
    );
    let new_icon = imported_page["items"][0]["toolPresentation"]["icons"][0]["src"]
        .as_str()
        .unwrap();
    assert!(new_icon.contains(new_id));
    assert_eq!(
        client
            .get(format!("{base}{new_icon}"))
            .send()
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap()
            .as_ref(),
        icon
    );
    server.shutdown().await.unwrap();
}
