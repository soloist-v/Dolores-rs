use crate::storage::{ChatItemRecord, SessionSummary};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub struct CoreSessionSummary {
    pub session: SessionSummary,
    pub agent_live_status: AgentLiveStatus,
}

pub struct SendInputResult {
    pub session: CoreSessionSummary,
    pub sessions: Vec<CoreSessionSummary>,
    pub timeline: Vec<ChatItemRecord>,
}

pub struct OpenWorkspaceResult {
    pub session: CoreSessionSummary,
    pub sessions: Vec<CoreSessionSummary>,
    pub timeline: Vec<ChatItemRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentLiveStatus {
    Alive,
    Dead,
}

impl AgentLiveStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Alive => "alive",
            Self::Dead => "dead",
        }
    }
}
