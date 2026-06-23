use super::data_home::{SessionStatus, WorkspaceKind};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub name: String,
    pub workspace_path: String,
    pub workspace_kind: WorkspaceKind,
    pub session_dir: String,
    pub created_at: String,
    pub updated_at: String,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub status: SessionStatus,
    pub current_model_id: String,
    pub initial_user_text: String,
    pub last_message_preview: String,
    pub metadata: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatItemRecord {
    pub id: i64,
    pub session_id: String,
    pub run_id: String,
    pub item_seq: i64,
    pub source_event_id: Option<i64>,
    pub ts: String,
    pub kind: String,
    pub role: Option<String>,
    pub turn: Option<i64>,
    pub generation_id: i64,
    pub reboot_depth: i64,
    pub phase: String,
    pub content: String,
    pub status: String,
    pub tool_call_id: Option<String>,
    pub tool_call_db_id: Option<i64>,
    pub stream_kind: Option<String>,
    pub metadata: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatTimelinePage {
    pub items: Vec<ChatItemRecord>,
    pub total: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCallRecord {
    pub id: i64,
    pub session_id: String,
    pub run_id: String,
    pub item_id: i64,
    pub tool_call_id: String,
    pub start_event_id: i64,
    pub result_event_id: Option<i64>,
    pub turn: Option<i64>,
    pub tool_name: String,
    pub args: Value,
    pub metadata: Value,
    pub result_text: Option<String>,
    pub status: String,
    pub started_at: String,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamChunkRecord {
    pub id: i64,
    pub item_id: i64,
    pub session_id: String,
    pub run_id: String,
    pub source_event_id: i64,
    pub chunk_seq: i64,
    pub ts: String,
    pub kind: String,
    pub content: String,
}
