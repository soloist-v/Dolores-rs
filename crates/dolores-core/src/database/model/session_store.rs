use chrono::{DateTime, Utc};
use rig_core::message::Message;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversationRecord {
    pub seq: u64,
    pub ts: DateTime<Utc>,
    pub message: Message,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppendConversationResult {
    pub seq: u64,
    pub history_message_id: i64,
    pub conversation_path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryMessageRecord {
    pub id: i64,
    pub session_id: String,
    pub conversation_seq: u64,
    pub ts: String,
    pub role: String,
    pub message: Message,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateSnapshotRecord {
    pub id: i64,
    pub session_id: String,
    pub history_message_id: Option<i64>,
    pub ts: String,
    pub state: Value,
}
