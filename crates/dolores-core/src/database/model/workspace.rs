use std::path::Path;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use strum::{AsRefStr, EnumString};

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, AsRefStr, EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum WorkspaceKind {
    #[default]
    Managed,
    External,
    Unknown,
}

impl WorkspaceKind {
    pub fn as_str(&self) -> &str {
        self.as_ref()
    }

    pub fn from_str(value: &str) -> Self {
        value.trim().parse().unwrap_or(Self::Unknown)
    }

    pub fn from_workspace_option(workspace: Option<&Path>) -> Self {
        if workspace.is_some() {
            Self::External
        } else {
            Self::Managed
        }
    }
}
