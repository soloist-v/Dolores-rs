#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error(transparent)]
    IO(#[from] std::io::Error),

    #[error("Unknown tool: {0}")]
    NotFound(String),

    #[error("Invalid arguments for {tool}: {message}")]
    InvalidArgs { tool: String, message: String },

    #[error("Tool {tool} unavailable: {reason}")]
    Unavailable { tool: String, reason: String },

    #[error("Execution timeout after {seconds}s: {tool}")]
    Timeout { tool: String, seconds: u64 },

    #[error("Permission denied: {0}")]
    PermissionDenied(String),

    #[error("Execution failed in {tool}: {message}")]
    ExecutionFailed { tool: String, message: String },

    #[error("{message}")]
    CapabilityDenied {
        tool: String,
        code: String,
        message: String,
        suppression_key: Option<String>,
        suggested_tool: Option<String>,
        suggested_action: Option<String>,
    },

    /// Content-mismatch error — the tool's expected content (e.g. `old_string`) did not
    /// match the actual file contents, or the file changed between a read and a write
    /// (TOCTOU). The `message` field embeds a 600-char file preview when available so the
    /// model can retry with corrected arguments without an extra `read_file` round-trip.
    ///
    /// Numeric code: 1008 (`content_mismatch`).
    #[error("{message}")]
    ContentMismatch {
        /// Tool that produced the mismatch (e.g. `"edit_file"`, `"write_file"`).
        tool: String,
        /// Display path of the affected file.
        path: String,
        /// Human-readable description, optionally including a content preview.
        message: String,
    },

    #[error("{0}")]
    Other(String),
}

impl ToolError {
    pub fn other(message: impl Into<String>) -> Self {
        Self::Other(message.into())
    }
}

impl From<anyhow::Error> for ToolError {
    fn from(error: anyhow::Error) -> Self {
        Self::Other(error.to_string())
    }
}
