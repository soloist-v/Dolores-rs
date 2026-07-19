use crate::config::ConfigTemplateContext;
use crate::tools::pfs::PfsToolRuntime;
use serde::Deserialize;
use std::path::Path;

pub mod load_tools;
use crate::agent::AgentManager;
use crate::database::model::{ToolSpecCfg, WorkspaceKind};
use crate::storage::{DataHome, SessionStore};
pub use load_tools::load_configured_tool_specs;

const RAW_STDOUT_LIMIT: usize = 8_000;
const RAW_STDERR_LIMIT: usize = 4_000;
const ADAPTER_STDOUT_LIMIT: usize = 2_000_000;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub struct LoadToolContext<'a> {
    pub workspace_path: &'a Path,
    pub workspace_kind: WorkspaceKind,
    pub parent_sess_store: &'a SessionStore,
    pub data_home: &'a DataHome,
    pub agent_manager: &'a AgentManager,
    pub pfs_runtime: &'a PfsToolRuntime,
    pub config_context: ConfigTemplateContext,
}
