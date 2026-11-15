use super::*;
use crate::tools::mcp::client::McpClient;
use crate::tools::mcp::resolver::{ResolvedMcpRuntime, ResolvedMcpServer};
use axum::extract::{Query, State};
use axum::response::sse::{Event, Sse as SseResponse};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use http::StatusCode;
use serde_json::{Value, json};
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;

#[derive(Clone, Copy, PartialEq)]
enum Behavior {
    Normal,
    HoldTool,
    NoEndpoint,
    ForeignEndpoint,
    GetError,
    PostError,
    InvalidMessage,
    Disconnect,
}

struct ServerState {
    behavior: Behavior,
    sender: Mutex<Option<mpsc::Sender<Result<Event, Infallible>>>>,
    requests: Mutex<Vec<(HeaderMap, Value)>>,
    disconnected: CancellationToken,
}

struct TestServer {
    url: Url,
    state: Arc<ServerState>,
    task: JoinHandle<()>,
}

impl TestServer {
    async fn start(behavior: Behavior) -> Self {
        let state = Arc::new(ServerState {
            behavior,
            sender: Mutex::new(None),
            requests: Mutex::new(Vec::new()),
            disconnected: CancellationToken::new(),
        });
        let app = Router::new()
            .route(
                "/legacy/sse",
                get(|| async { Redirect::temporary("/legacy/sse/") }),
            )
            .route("/legacy/sse/", get(open_stream))
            .route("/legacy/messages", post(receive_message))
            .with_state(state.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            url: Url::parse(&format!("http://{address}/legacy/sse")).unwrap(),
            state,
            task,
        }
    }

    fn config(&self) -> ResolvedMcpServer {
        ResolvedMcpServer {
            name: "legacy".into(),
            runtime: ResolvedMcpRuntime::Sse {
                url: self.url.clone(),
                headers: HashMap::from([(
                    HeaderName::from_static("x-api-key"),
                    HeaderValue::from_static("test-key"),
                )]),
                bearer_token: Some("Bearer test-token".into()),
            },
            tools_include: Vec::new(),
            tools_exclude: Vec::new(),
            connect_timeout_ms: 2_000,
            request_timeout_ms: 2_000,
        }
    }

    async fn wait_for_disconnect(&self) {
        timeout(Duration::from_secs(2), self.state.disconnected.cancelled())
            .await
            .expect("SSE response must close when the client is dropped or times out");
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn open_stream(State(state): State<Arc<ServerState>>, headers: HeaderMap) -> Response {
    state.requests.lock().unwrap().push((headers, Value::Null));
    if state.behavior == Behavior::GetError {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let (sender, receiver) = mpsc::channel(16);
    if state.behavior != Behavior::NoEndpoint {
        let endpoint = if state.behavior == Behavior::ForeignEndpoint {
            "http://example.invalid/messages"
        } else {
            "../messages?session_id=old-session"
        };
        // The endpoint is relative to the redirected URL, after a keepalive comment.
        sender
            .try_send(Ok(Event::default().comment("keepalive")))
            .unwrap();
        sender
            .try_send(Ok(Event::default().event("endpoint").data(endpoint)))
            .unwrap();
    }
    *state.sender.lock().unwrap() = Some(sender);
    let guard = state.disconnected.clone().drop_guard();
    let stream =
        futures_util::stream::unfold((receiver, guard), |(mut receiver, guard)| async move {
            receiver
                .recv()
                .await
                .map(|event| (event, (receiver, guard)))
        });
    // Heartbeats make a disconnected client observable even when no endpoint
    // event is ever sent; an entirely idle TCP response need not notice EOF.
    SseResponse::new(stream)
        .keep_alive(axum::response::sse::KeepAlive::new().interval(Duration::from_millis(20)))
        .into_response()
}

async fn receive_message(
    State(state): State<Arc<ServerState>>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
    Json(message): Json<Value>,
) -> StatusCode {
    assert_eq!(
        query.get("session_id").map(String::as_str),
        Some("old-session")
    );
    state
        .requests
        .lock()
        .unwrap()
        .push((headers, message.clone()));
    if state.behavior == Behavior::PostError {
        return StatusCode::BAD_GATEWAY;
    }
    let method = message["method"].as_str().unwrap();
    if method == "tools/list" && state.behavior == Behavior::Disconnect {
        state.sender.lock().unwrap().take();
        return StatusCode::ACCEPTED;
    }
    let Some(id) = message.get("id") else {
        assert!(matches!(
            method,
            "notifications/initialized" | "notifications/cancelled"
        ));
        return StatusCode::ACCEPTED;
    };
    if method == "tools/call" && state.behavior == Behavior::HoldTool {
        return StatusCode::ACCEPTED;
    }
    let result = match method {
        "initialize" => json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {"tools": {}, "resources": {}},
            "serverInfo": {"name": "legacy-server", "version": "1"}
        }),
        "tools/list" => json!({"tools": [{
            "name": "echo", "description": "Echo text",
            "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}}
        }]}),
        "tools/call" => {
            json!({"content": [{"type": "text", "text": message["params"]["arguments"]["text"]}]})
        }
        "resources/list" => json!({"resources": [{"uri": "legacy://example", "name": "example"}]}),
        "resources/read" => {
            json!({"contents": [{"uri": "legacy://example", "text": "legacy resource"}]})
        }
        _ => panic!("unexpected method {method}"),
    };
    let data = if state.behavior == Behavior::InvalidMessage && method == "tools/list" {
        "invalid JSON".into()
    } else {
        json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()
    };
    let sender = state.sender.lock().unwrap().clone().unwrap();
    sender
        .send(Ok(Event::default().event("message").data(data)))
        .await
        .unwrap();
    StatusCode::ACCEPTED
}

#[tokio::test]
async fn legacy_sse_initializes_lists_calls_and_reads_resources_with_auth() {
    let server = TestServer::start(Behavior::Normal).await;
    let client = McpClient::connect(server.config()).await.unwrap();
    let tools = client.list_tools().await.unwrap();
    assert_eq!(tools[0].name, "echo");
    let result = client
        .call_tool("echo", json!({"text": "hello legacy"}))
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(result).unwrap()["content"][0]["text"],
        "hello legacy"
    );
    assert!(client.supports_resources().await);
    let resources = client.list_resources(None).await.unwrap();
    assert_eq!(resources.resources[0].uri, "legacy://example");
    let resource = client.read_resource("legacy://example").await.unwrap();
    assert_eq!(
        serde_json::to_value(resource).unwrap()["contents"][0]["text"],
        "legacy resource"
    );
    {
        let requests = server.state.requests.lock().unwrap();
        assert_eq!(requests[0].0[header::ACCEPT], "text/event-stream");
        assert!(
            requests
                .iter()
                .all(
                    |(headers, _)| headers[header::AUTHORIZATION] == "Bearer test-token"
                        && headers["x-api-key"] == "test-key"
                )
        );
        assert!(
            requests
                .iter()
                .any(|(_, message)| message["method"] == "notifications/initialized")
        );
    }
    drop(client);
    server.wait_for_disconnect().await;
}

#[tokio::test]
async fn legacy_sse_connect_timeout_includes_waiting_for_endpoint_and_closes_stream() {
    let server = TestServer::start(Behavior::NoEndpoint).await;
    let mut config = server.config();
    config.connect_timeout_ms = 100;
    let error = McpClient::connect(config).await.err().unwrap();
    assert!(format!("{error:#}").contains("connect timed out"));
    server.wait_for_disconnect().await;
}

#[tokio::test]
async fn legacy_sse_reports_get_and_post_errors_and_rejects_foreign_endpoints() {
    for (behavior, expected) in [
        (Behavior::GetError, "401"),
        (Behavior::PostError, "502"),
        (Behavior::ForeignEndpoint, "same HTTP origin"),
    ] {
        let server = TestServer::start(behavior).await;
        let error = McpClient::connect(server.config()).await.err().unwrap();
        assert!(format!("{error:#}").contains(expected), "{error:#}");
        if behavior != Behavior::GetError {
            server.wait_for_disconnect().await;
        }
    }
}

#[tokio::test]
async fn legacy_sse_disconnect_and_invalid_messages_fail_pending_requests() {
    for behavior in [Behavior::Disconnect, Behavior::InvalidMessage] {
        let server = TestServer::start(behavior).await;
        let client = McpClient::connect(server.config()).await.unwrap();
        timeout(Duration::from_secs(1), client.list_tools())
            .await
            .unwrap()
            .unwrap_err();
        drop(client);
        server.wait_for_disconnect().await;
    }
}

#[test]
fn legacy_sse_event_limit_handles_chunked_crlf_and_multiline_data() {
    let mut size = EventSize::default();
    size.observe(b"event: message\r").unwrap();
    size.observe(b"\ndata: one\r\ndata: two\r\n\r").unwrap();
    size.observe(b"\n").unwrap();
    assert!(size.bytes < 3);
    size.observe(&vec![b'x'; MAX_EVENT_BYTES - 3]).unwrap();
    assert!(size.observe(b"xxxxx").is_err());
}

#[test]
fn legacy_sse_validates_message_endpoint_scheme_and_origin() {
    let base = Url::parse("https://example.com/sse").unwrap();
    assert_eq!(
        message_endpoint(&base, "/messages?session=a")
            .unwrap()
            .as_str(),
        "https://example.com/messages?session=a"
    );
    assert!(message_endpoint(&base, "http://example.com/messages").is_err());
    assert!(message_endpoint(&base, "https://example.com:8080/messages").is_err());
    assert!(message_endpoint(&base, "file:///tmp/messages").is_err());
}

#[tokio::test]
async fn cancellation_sends_mcp_notification_and_preserves_remote_outcome_unknown() {
    let server = TestServer::start(Behavior::HoldTool).await;
    let client = Arc::new(McpClient::connect(server.config()).await.unwrap());
    let cancellation = CancellationToken::new();
    let task = tokio::spawn({
        let client = client.clone();
        let cancel = cancellation.clone();
        async move {
            client
                .call_tool_cancelable("echo", json!({"text":"pending"}), cancel)
                .await
        }
    });
    timeout(Duration::from_secs(2), async {
        loop {
            if server
                .state
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|(_, value)| value["method"] == "tools/call")
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    cancellation.cancel();
    let error = timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert!(matches!(
        error.downcast_ref::<crate::tools::RuntimeError>(),
        Some(crate::tools::RuntimeError::OutcomeUnknown(_))
    ));
    let requests = server.state.requests.lock().unwrap();
    let original = &requests
        .iter()
        .find(|(_, request)| request["method"] == "tools/call")
        .unwrap()
        .1;
    let cancelled = &requests
        .iter()
        .find(|(_, request)| request["method"] == "notifications/cancelled")
        .unwrap()
        .1;
    assert_eq!(cancelled["params"]["requestId"], original["id"]);
    drop(requests);
    Arc::try_unwrap(client).ok().unwrap().close().await.unwrap();
    server.wait_for_disconnect().await;
}
