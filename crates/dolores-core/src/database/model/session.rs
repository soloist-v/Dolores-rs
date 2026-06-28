use super::workspace::WorkspaceKind;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SessionData {
    // 会话id == Main Agent ID
    pub id: String,
    // 会话名称
    pub name: String,
    // 为了实现每个回话都有自己的模型，默认模型只对新建回话生效
    pub current_model_id: String,
    // 会话的工作目录
    pub workspace_path: String,
    // 会话的工作目录的类型
    pub workspace_kind: WorkspaceKind,
    // 会话数据所在的目录
    pub session_dir: String,
    // 会话当前的状态
    pub status: SessionStatus,
    // 会话的额外数据
    pub metadata: Value,
    // 对话历史记录的sqlite路径，用存储、搜索、恢复Agent的历史对话数据
    pub conversation_path: String,
    // 会话的创建时间
    pub created_at: String,
    // 会话的最后更新时间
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
