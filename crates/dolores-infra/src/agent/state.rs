use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AgentRunState {
    Running,
    Stopping,
    Finalizing,
    Completed,
    Interrupted,
    Limited,
    Failed,
}
