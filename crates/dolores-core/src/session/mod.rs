mod create;
mod manager;

use crate::agent::manager::AgentHandle;
use crate::storage::SessionStore;
use crate::tools::toolset::ToolSet;
pub use create::create_or_open_session;
pub use manager::SessionManager;

#[derive(Clone)]
pub struct Session {
    toolset: ToolSet,
    agent: AgentHandle,
    session_store: SessionStore,
}

impl Session {
    pub fn new(toolset: ToolSet, agent: AgentHandle, session_store: SessionStore) -> Self {
        Self {
            toolset,
            agent,
            session_store,
        }
    }
    #[inline(always)]
    pub fn id(&self) -> &str {
        self.session_store.session_id()
    }

    pub fn toolset(&self) -> &ToolSet {
        &self.toolset
    }

    pub fn session_store(&self) -> &SessionStore {
        &self.session_store
    }

    pub fn agent_handle(&self) -> &AgentHandle {
        &self.agent
    }
}
