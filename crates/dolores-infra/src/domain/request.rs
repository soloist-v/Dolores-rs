use rig_core::message::UserContent;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Filters / pagination for session listing.
///
/// `kind` narrows the result set by `agent_kind` (e.g. home view asks for
/// `Main` only, while the sub-agent inspector asks for `Sub`); `None`
/// means "any kind", which is what the unfiltered inbox view wants.
///
/// `query` searches the session name, workspace path, and ID, while
/// `exclude_ids` removes sessions that are already present in the caller's
/// selection. `limit` caps the number of rows returned per call; `offset`
/// skips the first N rows for pagination. Both clamp to sane ranges so a
/// buggy caller can't accidentally request a million-row page.
#[derive(Debug, Serialize, Deserialize)]
pub struct QuerySessionReq {
    pub kind: Option<crate::database::model::AgentKind>,
    pub status: Option<crate::database::model::SessionStatus>,
    pub parent_id: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    pub query: Option<String>,
    #[serde(default)]
    pub exclude_ids: Vec<String>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

impl Default for QuerySessionReq {
    fn default() -> Self {
        Self {
            kind: None,
            status: None,
            parent_id: None,
            project_id: None,
            query: None,
            exclude_ids: Vec::new(),
            limit: Some(QuerySessionReq::DEFAULT_LIMIT),
            offset: Some(0),
        }
    }
}

impl QuerySessionReq {
    /// Defensive upper bound on `limit` — keeps a single page from
    /// pulling the whole table even when the caller ignores it.
    pub const DEFAULT_LIMIT: usize = 200;
    pub const MAX_LIMIT: usize = 1_000;

    pub fn agent_kind(kind: crate::database::model::AgentKind) -> Self {
        Self {
            kind: Some(kind),
            ..Self::default()
        }
    }

    /// Returns the effective `LIMIT` after clamping to
    /// `[1, MAX_LIMIT]`. `0` is treated as "use the default" so callers
    /// that explicitly disable paging still get a bounded result.
    pub fn effective_limit(&self) -> usize {
        match self.limit {
            Some(0) | None => Self::DEFAULT_LIMIT,
            Some(value) => value.clamp(1, Self::MAX_LIMIT),
        }
    }

    pub fn effective_offset(&self) -> usize {
        self.offset.unwrap_or(0)
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CreateSessionReq {
    #[serde(default)]
    pub input_source: Option<dolores_core::agent::InputSource>,
    pub user_input: Option<Vec<UserContent>>,
    pub workspace_dir: Option<PathBuf>,
    #[serde(default)]
    pub session_context: Option<CreateSessionContext>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CreateSessionContext {
    #[serde(default)]
    pub project: Option<ProjectContext>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProjectContext {
    Existing { project_id: String },
    Draft { name: String, root_path: PathBuf },
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SendInputReq {
    #[serde(default)]
    pub input_source: Option<dolores_core::agent::InputSource>,
    #[serde(default)]
    pub command_key: Option<String>,
    #[serde(default)]
    pub run_id: Option<String>,
    pub session_id: String,
    pub user_input: Vec<UserContent>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct QueryConversationReq {
    pub session_id: String,
    /// Maximum items to return. `None` uses the default; `Some(0)` is treated
    /// as one item so we never silently swallow an explicit zero into the
    /// default — that always looked like a caller bug.
    pub limit: Option<usize>,
    /// Opaque cursor bound to the session, generation and history revision.
    pub cursor: Option<String>,
}

impl QueryConversationReq {
    pub const DEFAULT_LIMIT: usize = 200;
    pub const MAX_LIMIT: usize = 1_000;

    pub fn effective_limit(&self) -> usize {
        match self.limit {
            None => Self::DEFAULT_LIMIT,
            Some(value) => value.clamp(1, Self::MAX_LIMIT),
        }
    }
}
#[derive(Debug, Serialize, Deserialize)]
pub struct UpdateSessionReq {
    pub session_id: String,
    pub name: String,
    pub current_model_id: Option<String>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct GetUserPendingReq {
    pub session_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QueryData {
    pub limit: Option<usize>,
    pub cursor: Option<i64>,
}

impl QueryData {
    pub const DEFAULT_LIMIT: usize = 200;
    pub const MAX_LIMIT: usize = 1000;

    pub fn effective_limit(&self) -> usize {
        match self.limit {
            Some(0) | None => Self::DEFAULT_LIMIT,
            Some(value) => value.clamp(1, Self::MAX_LIMIT),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QueryMcpServers {
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

impl QueryMcpServers {
    pub const DEFAULT_LIMIT: usize = 200;
    pub const MAX_LIMIT: usize = 1_000;

    pub fn effective_limit(&self) -> usize {
        match self.limit {
            Some(0) | None => Self::DEFAULT_LIMIT,
            Some(value) => value.clamp(1, Self::MAX_LIMIT),
        }
    }

    pub fn effective_offset(&self) -> usize {
        self.offset.unwrap_or(0)
    }
}
