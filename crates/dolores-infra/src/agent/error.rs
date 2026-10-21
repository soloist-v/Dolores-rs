use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error, Clone, Serialize, Deserialize)]
pub enum AgentRunError {
    #[error(
        "context token limit exceeded: source={origin}, estimated_tokens={estimated_tokens:?}, limit_tokens={limit_tokens:?}{detail}"
    )]
    ContextLimitExceeded {
        estimated_tokens: Option<usize>,
        limit_tokens: Option<usize>,
        origin: String,
        detail: String,
    },
    #[error("model api stream canceled")]
    StreamCancel,
    #[error("max_turns must be positive")]
    MaxTurnsIllegal,
    #[error("{0}")]
    LogMessageError(String),
    #[error("{0}")]
    AddUserMessageError(String),
    #[error("{0}")]
    AddSyntheticUserMessageError(String),
    #[error("{0}")]
    PrepareError(String),
    #[error("{0}")]
    UpdateLastExtDataError(String),
    #[error("{0}")]
    UpdateSessionUsageError(String),
    #[error("{0}")]
    CompletionError(String),
    #[error("partial response received; request was not replayed: {0}")]
    PartialCompletionError(String),
    #[error("model protocol error: {0}")]
    ProtocolError(String),
}

impl AgentRunError {
    pub fn context_limit(
        estimated_tokens: Option<usize>,
        limit_tokens: Option<usize>,
        source: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        let detail = detail.into();
        let detail = if detail.is_empty() {
            String::new()
        } else {
            format!(", detail={detail}")
        };
        Self::ContextLimitExceeded {
            estimated_tokens,
            limit_tokens,
            origin: source.into(),
            detail,
        }
    }

    pub fn is_context_limit(&self) -> bool {
        matches!(self, Self::ContextLimitExceeded { .. })
    }

    pub fn is_rebootable(&self) -> bool {
        self.is_context_limit()
    }
}
