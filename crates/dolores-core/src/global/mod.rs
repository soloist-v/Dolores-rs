use crate::agent::AgentManager;
use crate::session::SessionManager;
use crate::storage::DataHome;

#[derive(Clone)]
pub struct GlobalContext {
    session_manager: SessionManager,
    agent_manager: AgentManager,
    data_home: DataHome,
}

impl GlobalContext {
    pub fn new(data_home: DataHome) -> Self {
        Self {
            session_manager: SessionManager::new(),
            agent_manager: AgentManager::new(),
            data_home,
        }
    }
}

impl GlobalContext {
    #[inline]
    pub fn session_manager(&self) -> &SessionManager {
        &self.session_manager
    }
    #[inline]
    pub fn agent_manager(&self) -> &AgentManager {
        &self.agent_manager
    }
    #[inline]
    pub fn data_home(&self) -> &DataHome {
        &self.data_home
    }
}
