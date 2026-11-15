use crate::{
    mcp::BrowserMcp,
    runtime::{BrowserRuntime, ExtensionDriver},
};
use axum::{
    Router,
    extract::{
        State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::Response,
    routing::get,
};
use dolores_browser::{ClientMessage, Hello, HostMessage, MAX_MESSAGE_BYTES, PROTOCOL_VERSION};
use futures_util::{SinkExt, StreamExt};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
struct HttpState {
    runtime: Arc<BrowserRuntime>,
    token: Arc<str>,
    shutdown: CancellationToken,
}

pub fn router(server: BrowserMcp, token: String, shutdown: CancellationToken) -> Router {
    let state = HttpState {
        runtime: server.runtime.clone(),
        token: token.into(),
        shutdown: shutdown.clone(),
    };
    let mcp = StreamableHttpService::new(
        move || Ok(server.clone()),
        Arc::new(LocalSessionManager::default()),
        StreamableHttpServerConfig::default().with_cancellation_token(shutdown),
    );
    Router::new()
        .nest_service("/mcp", mcp)
        .route("/bridge", get(bridge))
        .route("/connections", get(connections))
        .route("/events", get(events))
        .layer(middleware::from_fn_with_state(state.clone(), authorize))
        .with_state(state)
}

async fn authorize(
    State(state): State<HttpState>,
    request: axum::extract::Request,
    next: Next,
) -> Result<Response, StatusCode> {
    // The bridge is private loopback IPC. Never accept web-page origins or URL tokens.
    if request.headers().contains_key("origin") {
        return Err(StatusCode::FORBIDDEN);
    }
    let authorization = request
        .headers()
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if authorization.strip_prefix("Bearer ") != Some(&state.token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(next.run(request).await)
}
async fn connections(State(state): State<HttpState>) -> axum::Json<serde_json::Value> {
    axum::Json(serde_json::json!({"connections":state.runtime.connections().await}))
}
async fn bridge(
    State(state): State<HttpState>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Result<Response, StatusCode> {
    if headers.contains_key("origin") {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(upgrade
        .max_message_size(MAX_MESSAGE_BYTES)
        .max_frame_size(MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| run_bridge(socket, state.runtime, state.shutdown)))
}
async fn run_bridge(
    mut socket: WebSocket,
    runtime: Arc<BrowserRuntime>,
    shutdown: CancellationToken,
) {
    let hello = tokio::time::timeout(std::time::Duration::from_secs(10), socket.recv()).await;
    let hello: Option<Hello> = match hello {
        Ok(Some(Ok(Message::Text(text)))) => match serde_json::from_str(&text) {
            Ok(ClientMessage::Hello { hello }) => Some(hello),
            _ => None,
        },
        _ => None,
    };
    let Some(hello) = hello.filter(|hello| hello.validate().is_ok()) else {
        let _ = socket.close().await;
        return;
    };
    let (sender, mut receiver) = mpsc::channel(64);
    let driver = ExtensionDriver::new(hello, sender);
    let id = driver.info.id.clone();
    if socket
        .send(Message::Text(
            serde_json::to_string(&HostMessage::Welcome {
                connection_id: id.clone(),
                protocol: PROTOCOL_VERSION,
            })
            .unwrap()
            .into(),
        ))
        .await
        .is_err()
    {
        return;
    }
    runtime.attach_extension(driver.clone()).await;
    let (mut sink, mut stream) = socket.split();
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = driver.closed.cancelled() => break,
            outgoing = receiver.recv() => match outgoing {
                Some(message) => if sink.send(Message::Text(serde_json::to_string(&message).unwrap().into())).await.is_err() { break; },
                None => break,
            },
            incoming = stream.next() => match incoming {
                Some(Ok(Message::Text(text))) => match serde_json::from_str::<ClientMessage>(&text) {
                    Ok(ClientMessage::Result { id, value, error }) => driver.complete(&id, value, error),
                    Ok(ClientMessage::Changed { entity, tab_id, .. }) if matches!(entity.as_str(), "tabs" | "document" | "network" | "console" | "downloads" | "windows") => runtime.changed(&id, &entity, tab_id),
                    Ok(ClientMessage::Ping) => if sink.send(Message::Text("{\"type\":\"pong\"}".into())).await.is_err() { break; },
                    Ok(ClientMessage::Accepted { .. }) => {},
                    _ => break,
                },
                Some(Ok(Message::Ping(data))) => { if sink.send(Message::Pong(data)).await.is_err() { break; } },
                Some(Ok(Message::Pong(_))) => {},
                _ => break,
            }
        }
    }
    driver.disconnect();
    runtime.disconnect(&id).await;
    let _ = sink.close().await;
}
async fn events(State(state): State<HttpState>, upgrade: WebSocketUpgrade) -> Response {
    let mut events = state.runtime.events.subscribe();
    upgrade.on_upgrade(move |mut socket| async move {
        loop {
            tokio::select! {
                _ = state.shutdown.cancelled() => break,
                incoming = socket.recv() => if incoming.is_none() || matches!(incoming, Some(Ok(Message::Close(_))) | Some(Err(_))) { break; },
                event = events.recv() => {
                    let value = match event { Ok(event) => serde_json::to_string(&event).unwrap(), Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => "{\"entity\":\"all\"}".into(), Err(_) => break };
                    if socket.send(Message::Text(value.into())).await.is_err() { break; }
                }
            }
        }
    })
}
