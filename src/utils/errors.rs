use thiserror::Error;

#[derive(Debug, Error)]
pub enum DoloresError {
    #[error(
        "context token limit exceeded: source={origin}, estimated_tokens={estimated_tokens:?}, limit_tokens={limit_tokens:?}{detail}"
    )]
    ContextLimitExceeded {
        estimated_tokens: Option<usize>,
        limit_tokens: Option<usize>,
        origin: String,
        detail: String,
    },
}

impl DoloresError {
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
}
