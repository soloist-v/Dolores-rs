use crate::config::ConfigTemplateContext;
use crate::tools::pfs::PfsToolRuntime;
use serde::Deserialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

mod load_tools;
mod main;
pub(crate) mod recovery;
mod sub;

use crate::agent::AgentManager;
use crate::database::model::WorkspaceKind;
use crate::storage::{DataHome, SessionStore};
use crate::tools::mcp::McpManager;
pub(crate) use load_tools::{load_configured_tool_specs, load_configured_tools};
pub(crate) use main::create_main_tools;
pub(crate) use sub::create_sub_tools;

const RAW_STDOUT_LIMIT: usize = 8_000;
const RAW_STDERR_LIMIT: usize = 4_000;
const ADAPTER_STDOUT_LIMIT: usize = 2_000_000;
const MANDATORY_WORKSPACE_TOOLS: &[&str] = &[
    "current_time",
    "list_files",
    "glob",
    "read_file",
    "write_file",
    "edit_file",
    "patch_file",
    "delete_path",
    "shell_command",
];
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Deserialize)]
pub enum ToolSpecCfg {
    Builtin(BuiltinToolCfg),
    Command(CommandToolCfg),
}

#[derive(Debug, Clone, Deserialize)]
pub struct BuiltinToolCfg {
    pub name: String,
    #[serde(default)]
    pub config: Option<Value>,
}

fn default_command_timeout_ms() -> u64 {
    30_000
}

#[derive(Debug, Clone, Deserialize)]
pub struct CommandToolCfg {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub readonly: bool,
    #[serde(default = "default_command_timeout_ms")]
    pub timeout_ms: u64,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    pub cwd: Option<String>,
    #[serde(default)]
    pub input_schema: Value,
    #[serde(default)]
    pub output: OutputAdapterCfg,
}

#[derive(Debug, Clone)]
pub struct LoadedToolSpecCfg {
    pub spec: ToolSpecCfg,
    pub manifest_dir: PathBuf,
}

impl LoadedToolSpecCfg {
    pub fn name(&self) -> &str {
        match &self.spec {
            ToolSpecCfg::Builtin(cfg) => &cfg.name,
            ToolSpecCfg::Command(cfg) => &cfg.name,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub enum OutputAdapterCfg {
    #[default]
    Raw,
    Json,
    /// NDJSON: parse stdout line by line (see `adapt_output`).
    JsonLines,
}

struct ManifestTemplateContext {
    config_context: ConfigTemplateContext,
    manifest_dir: PathBuf,
}

pub(crate) struct LoadToolContext<'a> {
    pub(crate) workspace_path: &'a Path,
    pub(crate) workspace_kind: WorkspaceKind,
    pub(crate) parent_sess_store: &'a SessionStore,
    pub(crate) data_home: &'a DataHome,
    pub(crate) agent_manager: &'a AgentManager,
    pub(crate) pfs_runtime: &'a PfsToolRuntime,
    pub(crate) mcp_manager: &'a Option<McpManager>,
    pub(crate) config_context: ConfigTemplateContext,
}
