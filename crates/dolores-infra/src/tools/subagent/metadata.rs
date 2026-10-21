use crate::agent::AgentRunStatus;
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
pub(super) struct SubAgentRequest {
    pub(super) task: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct SubAgentToolResult {
    pub(super) child_id: String,
    pub(super) status: AgentRunStatus,
    pub(super) task: String,
    pub(super) final_answer: String,
}
