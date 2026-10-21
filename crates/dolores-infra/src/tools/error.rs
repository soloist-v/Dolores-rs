use serde::Serialize;

/// Stable failure categories; messages never include credentials or raw protocol items.
#[derive(Debug, thiserror::Error, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum RuntimeError {
    #[error("tool was not exposed for this request: {0}")]
    NotExposed(String),
    #[error("tool permission revoked: {0}")]
    Revoked(String),
    #[error("tool runtime is draining")]
    Draining,
    #[error("scope or invocation cancelled before execution")]
    Cancelled,
    #[error("resource startup failed: {0}")]
    Startup(String),
    #[error("provider protocol error: {0}")]
    Protocol(String),
    #[error("{0}; worker remains supervised and external outcome may be unknown")]
    OutcomeUnknown(String),
}
