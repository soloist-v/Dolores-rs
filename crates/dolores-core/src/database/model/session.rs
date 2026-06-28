use super::workspace::WorkspaceKind;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SessionData {
    pub id: String,
    pub name: String,
    // 为了实现每个回话都有自己的模型，默认模型只对新建回话生效
    pub current_model_id: String,
    pub workspace_path: String,
    pub workspace_kind: WorkspaceKind,
    pub session_dir: String,
    pub status: SessionStatus,
    pub metadata: Value,
    pub conversation_path: String, // 对话历史记录的sqlite路径
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    #[default]
    Ready,
    Running,
    Completed,
    Error,
    Stopped,
    Interrupted,
    Shutdown,
    Unknown,
}

impl SessionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Error => "error",
            Self::Stopped => "stopped",
            Self::Interrupted => "interrupted",
            Self::Shutdown => "shutdown",
            Self::Unknown => "unknown",
        }
    }

    pub fn from_str(value: &str) -> Self {
        match value.trim() {
            "ready" => Self::Ready,
            "running" => Self::Running,
            "completed" => Self::Completed,
            "error" => Self::Error,
            "stopped" => Self::Stopped,
            "interrupted" => Self::Interrupted,
            "shutdown" => Self::Shutdown,
            _ => Self::Unknown,
        }
    }
}
