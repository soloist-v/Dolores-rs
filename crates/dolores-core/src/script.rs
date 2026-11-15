//! Script language selection. External runtime defaults live in installation resources.
use crate::installation::RuntimeKind;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Interpreter {
    #[default]
    Brush,
    #[serde(rename = "powershell")]
    PowerShell,
    Python,
    Lua,
    #[serde(rename = "javascript")]
    JavaScript,
    #[serde(rename = "typescript")]
    TypeScript,
}

impl Interpreter {
    pub fn runtime(self) -> Option<RuntimeKind> {
        match self {
            Self::Brush | Self::Lua => None,
            Self::PowerShell => Some(RuntimeKind::PowerShell),
            Self::Python => Some(RuntimeKind::Python),
            Self::JavaScript | Self::TypeScript => Some(RuntimeKind::Node),
        }
    }

    pub fn command(self) -> &'static str {
        match self {
            Self::Brush => "brush",
            Self::PowerShell => "pwsh",
            Self::Python => "python",
            Self::Lua => "lua",
            Self::JavaScript | Self::TypeScript => "node",
        }
    }
}
