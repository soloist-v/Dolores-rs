use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DataChangedEvent {
    Session { id: String },
    Conversation { id: i64, session_id: String },
    ConversationDelta { session_id: String },
    StreamCacheCleaned { session_id: String },
}
