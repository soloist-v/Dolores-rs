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
    Connecting {
        session_id: String,
        name: String,
    },
    Connected {
        session_id: String,
        name: String,
    },
    ConnectError {
        session_id: String,
        name: String,
        error: String,
    },
    FetchingTools {
        session_id: String,
        name: String,
    },
    FetchToolsError {
        session_id: String,
        name: String,
        error: String,
    },
    FetchedTools {
        session_id: String,
        name: String,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ContextRecoveryEvent {
    Start { session_id: String },
    Progress { session_id: String, message: String },
    End { session_id: String },
}
