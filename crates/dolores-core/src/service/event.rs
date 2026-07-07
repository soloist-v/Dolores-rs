use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DataEntityKind {
    SessionList,
    Session,
    Timeline,
    ChatItem,
    StreamChunk,
    ToolCall,
    Model,
    Settings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataChangedEvent {
    pub session_id: Option<String>,
    pub entity_kind: DataEntityKind,
    pub entity_id: Option<String>,
    pub seq: Option<i64>,
    pub reason: Option<String>,
}
