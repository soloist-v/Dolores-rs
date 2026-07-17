use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DataChangedEvent {
    Session { id: String },
    Conversation { id: i64, session_id: String },
    ConversationDelta { session_id: String },
    StreamCacheCleaned { session_id: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum McpStateChangedEvent {
    Connecting { session_id: String },
    Connected { session_id: String },
    Error { session_id: String, error: String },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ContextRecoveryEvent {
    Start { session_id: String },
    Progress { session_id: String, message: String },
    End { session_id: String },
}
