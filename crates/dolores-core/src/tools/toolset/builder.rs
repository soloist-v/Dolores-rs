use crate::agent::AgentManager;
use crate::storage::DataHome;

pub struct ToolSetBuilder {
    pub session_id: String,
    pub agent_manager: AgentManager,
    pub data_home: DataHome,
}
