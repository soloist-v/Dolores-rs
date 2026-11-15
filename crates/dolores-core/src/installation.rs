//! Installer protocol and resource identities. No execution or storage dependencies.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    Environment,
    BrowserExtension,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeKind {
    Node,
    Python,
    Uv,
    #[serde(rename = "powershell")]
    PowerShell,
    Lua,
}

impl RuntimeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Node => "node",
            Self::Python => "python",
            Self::Uv => "uv",
            Self::PowerShell => "powershell",
            Self::Lua => "lua",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyLifetime {
    #[default]
    Registered,
    Forever,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputDeclaration {
    #[serde(flatten)]
    pub target: ResourceTarget,
    pub key: String,
    #[serde(default)]
    pub lifetime: KeyLifetime,
}

/// Predictable resource identity, declared before running any external effects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ResourceTarget {
    Environment {
        runtime: RuntimeKind,
        root: String,
    },
    BrowserExtension {
        browser: String,
        profile: String,
        extension_id: String,
    },
}

impl ResourceTarget {
    pub fn kind(&self) -> ResourceKind {
        match self {
            Self::Environment { .. } => ResourceKind::Environment,
            Self::BrowserExtension { .. } => ResourceKind::BrowserExtension,
        }
    }
}

impl OutputDeclaration {
    pub fn kind(&self) -> ResourceKind {
        self.target.kind()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputKind {
    String,
    Directory,
    Choice,
    /// JSON array of strings, edited as one item per line in the UI.
    StringList,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstallerInput {
    pub label: String,
    pub kind: InputKind,
    #[serde(default)]
    pub default: Option<String>,
    #[serde(default)]
    pub choices: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstallerScripts {
    pub install: String,
    pub verify: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstallerManifest {
    pub protocol: u32,
    pub id: String,
    pub version: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub icon: Option<String>,
    pub platforms: Vec<String>,
    #[serde(default)]
    pub inputs: BTreeMap<String, InstallerInput>,
    pub outputs: Vec<OutputDeclaration>,
    pub scripts: InstallerScripts,
    #[serde(default)]
    pub resources: Vec<String>,
    #[serde(default)]
    pub requires: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ResourceData {
    Environment {
        runtime: RuntimeKind,
        root: String,
        version: String,
        commands: BTreeMap<String, String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    BrowserExtension {
        browser: String,
        profile: String,
        extension_id: String,
        version: String,
        installation_method: String,
        location: String,
    },
}

impl ResourceData {
    pub fn target(&self) -> ResourceTarget {
        match self {
            Self::Environment { runtime, root, .. } => ResourceTarget::Environment {
                runtime: *runtime,
                root: root.clone(),
            },
            Self::BrowserExtension {
                browser,
                profile,
                extension_id,
                ..
            } => ResourceTarget::BrowserExtension {
                browser: browser.clone(),
                profile: profile.clone(),
                extension_id: extension_id.clone(),
            },
        }
    }
    pub fn kind(&self) -> ResourceKind {
        match self {
            Self::Environment { .. } => ResourceKind::Environment,
            Self::BrowserExtension { .. } => ResourceKind::BrowserExtension,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceSpec {
    pub key: String,
    pub name: String,
    #[serde(flatten)]
    pub data: ResourceData,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstallerResult {
    pub protocol: u32,
    pub resources: Vec<ResourceSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallerPackage {
    pub digest: String,
    pub manifest: InstallerManifest,
    pub builtin: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallPlan {
    pub id: String,
    pub package: InstallerPackage,
    pub inputs: BTreeMap<String, String>,
    pub outputs: Vec<OutputDeclaration>,
    pub created_at: i64,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallState {
    Queued,
    Running,
    WaitingForUser,
    NeedsAttention,
    Succeeded,
    Cancelled,
    Abandoned,
}

impl InstallState {
    pub fn active(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallJob {
    pub id: String,
    pub plan: InstallPlan,
    pub state: InstallState,
    pub message: String,
    pub log: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledResource {
    pub id: String,
    pub job_id: Option<String>,
    pub created_at: i64,
    #[serde(flatten)]
    pub spec: ResourceSpec,
}
