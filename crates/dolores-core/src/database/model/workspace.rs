use std::path::Path;
use serde::{Deserialize, Serialize};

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
