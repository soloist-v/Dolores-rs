use crate::agent::AgentManager;
use crate::storage::DataHome;

#[derive(Clone)]
pub struct GlobalContext {
    agent_manager: AgentManager,
    data_home: DataHome,
}

impl GlobalContext {
    pub fn new(data_home: DataHome) -> Self {
        Self {
            agent_manager: AgentManager::new(),
            data_home,
        }
    }
}

impl GlobalContext {
    #[inline]
    pub fn agent_manager(&self) -> &AgentManager {
        &self.agent_manager
    }
    #[inline]
    pub fn data_home(&self) -> &DataHome {
        &self.data_home
    }
}
