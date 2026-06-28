use crate::config::ConfigTemplateContext;
use crate::tools::pfs::PfsToolRuntime;
use serde::Deserialize;
use serde_json::Value;
use std::path::PathBuf;

mod load_tools;
pub use load_tools::{load_configured_tool_specs, load_configured_tools};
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
    pub description: Option<String>,
    pub input_schema: Option<Value>,
    pub readonly: Option<bool>,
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
    spec: ToolSpecCfg,
    manifest_dir: PathBuf,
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
    RipgrepJson {
        limit_arg: Option<String>,
    },
}

#[derive(Clone)]
struct ToolLoadContext {
    config_context: ConfigTemplateContext,
    manifest_dir: PathBuf,
    pfs_runtime: PfsToolRuntime,
    command_timeout_max_ms: u64,
}

struct ManifestTemplateContext {
    config_context: ConfigTemplateContext,
    manifest_dir: PathBuf,
}
