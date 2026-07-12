use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DataChangedEvent {
    Conversation { id: i64, session_id: String },
    ConversationDelta { session_id: String },
    StreamFinalized { session_id: String },
    Session { id: String },
}
