use rig_core::message::UserContent;
use rig_core::OneOrMany;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Filters / pagination for session listing.
///
/// `kind` narrows the result set by `agent_kind` (e.g. home view asks for
/// `Main` only, while the sub-agent inspector asks for `Sub`); `None`
/// means "any kind", which is what the unfiltered inbox view wants.
///
/// `limit` caps the number of rows returned per call; `offset` skips the
/// first N rows for pagination. Both clamp to sane ranges so a buggy
/// caller can't accidentally request a million-row page or a negative
/// offset.
#[derive(Debug, Serialize, Deserialize)]
pub struct QuerySessionReq {
    pub kind: Option<crate::database::model::AgentKind>,
    pub status: Option<crate::database::model::SessionStatus>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

impl Default for QuerySessionReq {
    fn default() -> Self {
        Self {
            kind: None,
            status: None,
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
    pub user_input: Option<OneOrMany<UserContent>>,
    pub workspace_dir: Option<PathBuf>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct OpenSessionReq {
    pub session_id: String,
    pub user_input: Option<OneOrMany<UserContent>>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct QueryConversationReq {
    pub session_id: String,
    pub limit: Option<usize>,
    pub cursor: Option<String>,
}

impl QueryConversationReq {
    pub const DEFAULT_LIMIT: usize = 200;
    pub const MAX_LIMIT: usize = 1_000;

    pub fn effective_limit(&self) -> usize {
        match self.limit {
            Some(0) | None => Self::DEFAULT_LIMIT,
            Some(value) => value.clamp(1, Self::MAX_LIMIT),
        }
    }

    pub fn cursor_id(&self) -> anyhow::Result<i64> {
        let Some(cursor) = self
            .cursor
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            return Ok(0);
        };
        let id = cursor
            .parse::<i64>()
            .map_err(|err| anyhow::anyhow!("invalid conversation cursor `{cursor}`: {err}"))?;
        Ok(id.max(0))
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
