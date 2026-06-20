use crate::model::ModelCapabilities;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct ProviderRecord {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub key: String,
}

#[derive(Debug, Clone)]
pub struct ModelRecord {
    pub id: String,
    pub provider_id: String,
    pub name: String,
    pub api_model: String,
    pub capabilities: ModelCapabilities,
    pub is_default: bool,
    pub max_retries: usize,
    pub max_context_tokens: Option<usize>,
    pub max_completion_tokens: Option<usize>,
    pub parallel_tool_calls: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct ResolvedModelConfig {
    pub id: Option<String>,
    pub base_url: String,
    pub key: String,
    pub api_model: String,
    pub capabilities: ModelCapabilities,
    pub max_retries: usize,
    pub max_context_tokens: Option<usize>,
    pub max_completion_tokens: Option<usize>,
    pub parallel_tool_calls: Option<bool>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpServerTransport {
    #[default]
    Stdio,
    StreamableHttp,
    Sse,
    Unknown,
}

impl McpServerTransport {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::StreamableHttp => "streamable_http",
            Self::Sse => "sse",
            Self::Unknown => "unknown",
        }
    }

    pub fn from_str(value: &str) -> Self {
        match value.trim() {
            "stdio" => Self::Stdio,
            "http" | "streamable_http" | "streamable-http" => Self::StreamableHttp,
            "sse" => Self::Sse,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpToolExposeMode {
    #[default]
    Direct,
    Proxy,
    Unknown,
}

impl McpToolExposeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Proxy => "proxy",
            Self::Unknown => "unknown",
        }
    }

    pub fn from_str(value: &str) -> Self {
        match value.trim() {
            "direct" => Self::Direct,
            "proxy" => Self::Proxy,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone)]
pub struct McpServerRecord {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub transport: McpServerTransport,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub env: Value,
    pub url: Option<String>,
    pub headers: Value,
    pub auth: Option<String>,
    pub timeout_ms: Option<u64>,
    pub connect_timeout_ms: Option<u64>,
    pub tools_include: Vec<String>,
    pub tools_exclude: Vec<String>,
    pub expose: McpToolExposeMode,
    pub source: String,
    pub metadata: Value,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceKind {
    #[default]
    Managed,
    External,
    Unknown,
}

impl WorkspaceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Managed => "managed",
            Self::External => "external",
            Self::Unknown => "unknown",
        }
    }

    pub fn from_str(value: &str) -> Self {
        match value.trim() {
            "managed" => Self::Managed,
            "external" => Self::External,
            _ => Self::Unknown,
        }
    }

    pub fn from_workspace_option(workspace: Option<&Path>) -> Self {
        if workspace.is_some() {
            Self::External
        } else {
            Self::Managed
        }
    }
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
    RuntimeStopped,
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
            Self::RuntimeStopped => "runtime_stopped",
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
            "runtime_stopped" | "runtime stopped" => Self::RuntimeStopped,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RuntimeSessionPaths {
    pub session_id: String,
    pub workspace: PathBuf,
    pub workspace_kind: WorkspaceKind,
    pub session_dir: PathBuf,
    pub private_dir: PathBuf,
    pub process_dir: PathBuf,
}

#[derive(Debug, Clone)]
pub struct SessionMetadata {
    pub id: String,
    pub name: String,
    pub workspace_path: String,
    pub workspace_kind: WorkspaceKind,
    pub session_dir: String,
    pub status: SessionStatus,
    pub metadata: Value,
}
