use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone)]
pub struct McpServerData {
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
