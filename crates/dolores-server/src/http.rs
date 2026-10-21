use crate::{WebAsset, operations, runtime::Application};
use axum::{
    Json, Router,
    body::Body,
    extract::{
        Path, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{Request, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::sync::Arc;
use tokio::sync::watch;
#[derive(Clone)]
struct HttpState {
    app: Arc<Application>,
    assets: &'static [WebAsset],
    stop: watch::Receiver<bool>,
}
pub fn router(
    app: Arc<Application>,
    assets: &'static [WebAsset],
    stop: watch::Receiver<bool>,
) -> Router {
    Router::new()
        .route("/api/events", get(events))
        .route("/api/{operation}", post(operation))
        .fallback(get(asset))
        .layer(axum::extract::DefaultBodyLimit::max(32 * 1024 * 1024))
        .layer(middleware::from_fn(cors))
        .with_state(HttpState { app, assets, stop })
}
async fn operation(
    State(state): State<HttpState>,
    Path(operation): Path<String>,
    Json(args): Json<Value>,
) -> Response {
    match operations::dispatch(state.app, &operation, args).await {
        Ok(Value::Null)
            if ![
                "load_tool_call",
                "get_agent_plan",
                "get_tool_runtime_state",
                "event_state",
            ]
            .contains(&operation.as_str()) =>
        {
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(value) => Json(value).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error).into_response(),
    }
}
async fn events(State(state): State<HttpState>, ws: WebSocketUpgrade) -> Response {
    // Receiver exists before ready is sent; changes during the initial query stay queued.
    let rx = state.app.events.subscribe();
    ws.on_upgrade(move |socket| stream(socket, state, rx))
}
async fn stream(
    socket: WebSocket,
    state: HttpState,
    mut rx: tokio::sync::broadcast::Receiver<crate::events::Invalidation>,
) {
    let (mut tx, mut incoming) = socket.split();
    if tx
        .send(Message::Text(state.app.events.ready().to_string().into()))
        .await
        .is_err()
    {
        return;
    }
    let mut stopped = state.stop;
    let mut heartbeat = tokio::time::interval(std::time::Duration::from_secs(20));
    loop {
        let message = tokio::select! {
            _=stopped.wait_for(|stop|*stop)=>break,
            value=rx.recv()=>match value {
                Ok(value)=>Message::Text(serde_json::to_string(&value).unwrap().into()),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_))=>Message::Text("{\"type\":\"resync\"}".into()),
                Err(tokio::sync::broadcast::error::RecvError::Closed)=>break,
            },
            _=heartbeat.tick()=>Message::Ping(Vec::new().into()),
            message=incoming.next()=>match message {
                Some(Ok(Message::Ping(data)))=>Message::Pong(data),
                Some(Ok(Message::Close(_)))|None|Some(Err(_))=>break,
                _=>continue,
            }
        };
        // A slow client cannot delay other clients or prevent host shutdown.
        if !matches!(
            tokio::time::timeout(std::time::Duration::from_secs(10), tx.send(message)).await,
            Ok(Ok(()))
        ) {
            break;
        }
    }
    let _ = tx.close().await;
}
async fn asset(State(state): State<HttpState>, request: Request<Body>) -> Response {
    let path = request.uri().path().trim_start_matches('/');
    if path.starts_with("api/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let requested = if path.is_empty() { "index.html" } else { path };
    let found = state
        .assets
        .iter()
        .find(|asset| asset.path == requested)
        .or_else(|| {
            (!requested.contains('.'))
                .then(|| state.assets.iter().find(|asset| asset.path == "index.html"))
                .flatten()
        });
    match found {
        Some(asset) => (
            [
                (header::CONTENT_TYPE, asset.content_type),
                (header::CACHE_CONTROL, "no-cache"),
            ],
            asset.bytes,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}
async fn cors(request: Request<Body>, next: Next) -> Response {
    let origin = request.headers().get(header::ORIGIN).cloned();
    let allowed = origin
        .as_ref()
        .and_then(|o| o.to_str().ok())
        .map(|origin| {
            let same_host = request
                .headers()
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|host| {
                    origin == format!("http://{host}") || origin == format!("https://{host}")
                });
            same_host
                || [
                    "tauri://localhost",
                    "http://tauri.localhost",
                    "https://tauri.localhost",
                    "http://127.0.0.1:1460",
                    "http://localhost:1460",
                ]
                .contains(&origin)
        })
        .unwrap_or(true);
    if !allowed {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = if request.method() == axum::http::Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(request).await
    };
    if let Some(origin) = origin {
        response
            .headers_mut()
            .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        response.headers_mut().insert(
            header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
            "true".parse().unwrap(),
        );
        response.headers_mut().insert(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            "content-type".parse().unwrap(),
        );
        response.headers_mut().insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            "POST, GET, OPTIONS".parse().unwrap(),
        );
        response
            .headers_mut()
            .insert(header::VARY, "Origin".parse().unwrap());
    }
    response
}
