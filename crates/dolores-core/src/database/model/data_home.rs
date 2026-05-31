use crate::model::{ModelCapabilities, ModelKind};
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
    pub kind: ModelKind,
    pub capabilities: ModelCapabilities,
    pub is_default: bool,
    pub max_retries: usize,
    pub max_context_tokens: usize,
    pub max_completion_tokens: usize,
    pub parallel_tool_calls: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct ResolvedModelConfig {
    pub id: Option<String>,
    pub base_url: String,
    pub key: String,
    pub api_model: String,
    pub kind: ModelKind,
    pub capabilities: ModelCapabilities,
    pub max_retries: usize,
    pub max_context_tokens: usize,
    pub max_completion_tokens: usize,
    pub parallel_tool_calls: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceKind {
    Managed,
    External,
}

impl WorkspaceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Managed => "managed",
            Self::External => "external",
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
    pub workspace_kind: String,
    pub session_dir: String,
    pub status: String,
    pub metadata_json: String,
}
