#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error(
        "context token limit exceeded: source={origin}, estimated_tokens={estimated_tokens:?}, limit_tokens={limit_tokens:?}{detail}"
    )]
    ContextLimitExceeded {
        estimated_tokens: Option<usize>,
        limit_tokens: Option<usize>,
        origin: String,
        detail: String,
    },

    #[error("private_dir is required to reboot an Agent")]
    PrivateDirRequiredForReboot,

    #[error("bootstrap state is invalid: {0}")]
    BootstrapInvalid(String),

    #[error("bootstrap state is missing at {0}")]
    BootstrapMissing(String),

    #[error("rebuild depth {depth} exceeds configured max {max}")]
    RebootDepthExceeded { depth: usize, max: usize },

    #[error("builder agent failed during rebuild: {0}")]
    BuilderRunFailed(String),

    #[error(transparent)]
    Http(#[from] reqwest::Error),

    #[error(transparent)]
    Anyhow(#[from] anyhow::Error),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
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

    pub fn msg(message: impl Into<String>) -> Self {
        anyhow::anyhow!(message.into()).into()
    }

    pub fn is_context_limit(&self) -> bool {
        matches!(self, Self::ContextLimitExceeded { .. })
    }

    pub fn is_rebootable(&self) -> bool {
        self.is_context_limit()
    }
}
