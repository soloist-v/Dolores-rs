mod builder;

use crate::agent::AgentManager;
use crate::config::ConfigTemplateContext;
use crate::database::model::{AgentKind, SessionData, Table, WorkspaceKind};
use crate::storage::{DataHome, SessionStore};
use crate::tools::base::create_base_tools;
use crate::tools::configured::{
    BuiltinToolCfg, LoadedToolSpecCfg, ToolSpecCfg, load_configured_tool_specs,
};
use crate::tools::mcp::{McpManager, get_mcp_servers};
use crate::tools::pfs::PfsToolRuntime;
use crate::tools::subagent::create_subagent_tool;
use crate::tools::{ToolRegistry, ToolSpec, configured, conversation, pfs, subagent};
use anyhow::bail;
use std::path::PathBuf;
use std::sync::Arc;

use crate::tools::configured::recovery::create_recovery_tools;
use crate::utils::paths::current_exe_dir;
pub use builder::ToolSetBuilder;

#[derive(Clone)]
pub struct ToolSet {
    inner: Arc<Inner>,
}

struct Inner {
    session_id: String,
    workspace: PathBuf,
    workspace_kind: WorkspaceKind,
    agent_manager: AgentManager,
    session_store: SessionStore,
    data_home: DataHome,
    pfs: PfsToolRuntime,
    mcp_manager: McpManager,
}

impl ToolSet {
    pub async fn create(opt: ToolSetBuilder) -> crate::Result<Self> {
        let sess_store = opt.data_home.open_session(opt.session_id.as_str()).await?;
        let sess_data =
            SessionData::find_by_id(opt.data_home.db_pool(), sess_store.session_id()).await?;
        let workspace = std::path::Path::new(sess_data.workspace_path.as_str()).to_path_buf();
        let pfs =
            PfsToolRuntime::create(workspace.clone(), sess_store.processes_dir().to_path_buf())
                .await?;
        let ctx = ConfigTemplateContext {
            workspace: workspace.clone(),
            data_home: opt.data_home.root().to_path_buf(),
            session_id: opt.session_id.clone(),
            session_dir: sess_store.root().to_path_buf(),
            exe_dir: current_exe_dir().unwrap_or(PathBuf::new()),
            private_dir: sess_store.private_dir().root().to_path_buf(),
            this_dir: Default::default(),
        };
        let mcp_servers = get_mcp_servers(opt.data_home.db_pool(), &ctx).await;
        let mcp_manager = McpManager::new(mcp_servers);
        Ok(Self {
            inner: Arc::new(Inner {
                session_id: opt.session_id,
                workspace,
                workspace_kind: sess_data.workspace_kind,
                agent_manager: opt.agent_manager,
                session_store: sess_store,
                data_home: opt.data_home,
                pfs,
                mcp_manager,
            }),
        })
    }
}

impl ToolSet {
    pub async fn create_tools(&self, agent_kind: AgentKind) -> anyhow::Result<ToolRegistry> {
        match agent_kind {
            AgentKind::Main => self.create_main_tools().await,
            AgentKind::Sub => self.create_sub_tools().await,
            AgentKind::Recovery => self.create_recovery_tools().await,
        }
    }

    #[inline(always)]
    pub fn create_base_tools(&self) -> Vec<ToolSpec> {
        create_base_tools(self.inner.workspace.as_path())
    }

    async fn builtin_tool<'a>(&self, cfg: BuiltinToolCfg) -> anyhow::Result<ToolSpec> {
        let tool = match cfg.name.as_str() {
            pfs::NAME => pfs::create_terminal_tool(self.inner.pfs.clone(), cfg.config)?,
            crate::tools::computer_control::NAME => {
                crate::tools::computer_control::create_computer_control_tool()?
            }
            crate::tools::websearch::NAME => {
                crate::tools::websearch::create_websearch_tool(cfg.config)?
            }
            subagent::NAME => self.create_subagent_tool(),
            conversation::search::NAME => conversation::search::make(
                self.inner.session_id.clone(),
                self.inner.data_home.clone(),
            ),
            _ => bail!("unknown builtin tool: {}", cfg.name),
        };
        Ok(tool)
    }

    pub fn create_subagent_tool(&self) -> ToolSpec {
        let runtime = subagent::SubAgentToolRuntime {
            workspace_path: self.inner.workspace.to_path_buf(),
            workspace_kind: self.inner.workspace_kind,
            parent_sess_id: self.inner.session_store.session_id().to_string(),
            data_home: self.inner.data_home.clone(),
            agent_manager: self.inner.agent_manager.clone(),
            pfs_runtime: self.inner.pfs.clone(),
            toolset: self.clone(),
        };
        create_subagent_tool(runtime)
    }

    pub async fn load_configured_tools<'a>(
        &self,
        tool_specs: &[LoadedToolSpecCfg],
    ) -> anyhow::Result<ToolRegistry> {
        let mut registry = ToolRegistry::default();
        for entry in tool_specs {
            match entry.spec.clone() {
                ToolSpecCfg::Builtin(cfg) => {
                    registry.register(self.builtin_tool(cfg).await?)?;
                }
                ToolSpecCfg::Command(cfg) => registry.register(
                    configured::load_tools::command_tool(self.get_config_ctx(), cfg)?,
                )?,
            }
        }
        Ok(registry)
    }

    pub async fn create_main_tools<'a>(&self) -> anyhow::Result<ToolRegistry> {
        let ctx = self.get_config_ctx();
        let tools_cfg = load_configured_tool_specs(ctx.clone(), crate::config::TOOLS_DIRS).await?;
        let mut tools = self.load_configured_tools(tools_cfg.as_slice()).await?;
        if let Err(e) = tools.merge(create_base_tools(self.inner.workspace.as_path())) {
            crate::error!("error merge tools: {}", e);
        }
        let mcp_tools = self
            .inner
            .mcp_manager
            .fetch_tools(self.inner.session_id.as_str(), AgentKind::Main)
            .await
            .unwrap_or_else(|e| {
                crate::error!("{}", e);
                vec![]
            });
        if let Err(e) = tools.merge(mcp_tools) {
            crate::error!("error adding tools: {}", e);
        }
        Ok(tools)
    }

    pub async fn create_sub_tools(&self) -> anyhow::Result<ToolRegistry> {
        let ctx = self.get_config_ctx();
        let tools_cfg = load_configured_tool_specs(ctx.clone(), crate::config::TOOLS_DIRS).await?;
        let tools_cfg = tools_cfg
            .into_iter()
            .filter(|a| a.name() != subagent::NAME)
            .collect::<Vec<_>>();
        let mut tools = self.load_configured_tools(tools_cfg.as_slice()).await?;
        if let Err(e) = tools.merge(create_base_tools(self.inner.workspace.as_path())) {
            crate::error!("error merge tools: {}", e);
        }
        let mcp_tools = self
            .inner
            .mcp_manager
            .fetch_tools(self.inner.session_id.as_str(), AgentKind::Sub)
            .await
            .unwrap_or_else(|e| {
                crate::error!("{}", e);
                vec![]
            });
        if let Err(e) = tools.merge(mcp_tools) {
            crate::error!("error adding tools: {}", e);
        }
        Ok(tools)
    }

    pub async fn create_recovery_tools(&self) -> anyhow::Result<ToolRegistry> {
        let mut tools = ToolRegistry::default();
        if let Err(e) = tools.merge(create_recovery_tools(
            &self.inner.workspace,
            self.inner.session_id.clone(),
            self.inner.data_home.clone(),
        )) {
            crate::error!("error merge tools: {}", e);
        }
        let mcp_tools = self
            .inner
            .mcp_manager
            .fetch_tools(self.inner.session_id.as_str(), AgentKind::Recovery)
            .await
            .unwrap_or_else(|e| {
                crate::error!("{}", e);
                vec![]
            });
        if let Err(e) = tools.merge(mcp_tools) {
            crate::error!("error adding tools: {}", e);
        }
        Ok(tools)
    }

    fn get_config_ctx(&self) -> ConfigTemplateContext {
        ConfigTemplateContext {
            workspace: self.inner.workspace.clone(),
            data_home: self.inner.data_home.root().to_path_buf(),
            session_id: self.inner.session_id.clone(),
            session_dir: self.inner.session_store.root().to_path_buf(),
            exe_dir: current_exe_dir().unwrap_or(PathBuf::new()),
            private_dir: self.inner.session_store.private_dir().root().to_path_buf(),
            this_dir: Default::default(),
        }
    }
}
