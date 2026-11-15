use dolores_core::agent::cooperation::AgentSummary;
use dolores_infra::storage::conversation::run::ConversationRun;
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentOverviewRequest {
    #[serde(default)]
    pub offset: usize,
    pub limit: Option<usize>,
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub active_only: bool,
    pub selected_agent_id: Option<String>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCounts {
    pub total: usize,
    pub running: usize,
    pub waiting: usize,
    pub idle: usize,
    pub closed: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentOverviewEntry {
    pub agent: AgentSummary,
    pub last_run: Option<ConversationRun>,
    pub available: bool,
    pub error: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentOverviewGroup {
    pub session_id: String,
    pub title: String,
    pub agents: Vec<AgentOverviewEntry>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentOverview {
    pub groups: Vec<AgentOverviewGroup>,
    pub counts: AgentCounts,
    pub total_groups: usize,
    pub offset: usize,
    pub has_more: bool,
    pub selected: Option<AgentOverviewEntry>,
}
