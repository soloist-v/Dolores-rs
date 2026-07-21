mod builder;

use crate::agent::AgentManager;
use crate::config::ConfigTemplateContext;
use crate::database::model::{
    AgentKind, InstalledTool, SessionData, Table, ToolSpecCfg, WorkspaceKind,
};
use crate::service::session_resource::{self, SessionResourceKind, SessionResourcePolicy};
use crate::storage::{DataHome, SessionStore};
use crate::tools::configured::prepare_custom_tool_specs;
use crate::tools::mcp::{McpManager, get_mcp_servers};
use crate::tools::pfs::PfsToolRuntime;
use crate::tools::subagent::create_subagent_tool;
use crate::tools::{ToolRegistry, ToolSpec, configured, conversation, pfs, subagent};
use std::path::PathBuf;
use std::sync::Arc;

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
            exe_dir: current_exe_dir().unwrap_or(PathBuf::new()),
            data_home: opt.data_home.root().to_path_buf(),
            tools_dir: opt.data_home.tools_dir().to_path_buf(),
            session_dir: sess_store.root().to_path_buf(),
            workspace: workspace.clone(),
        };
        let mcp_servers =
            get_mcp_servers(opt.data_home.db_pool(), &ctx, sess_store.session_id()).await;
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

    pub async fn create_main_tools<'a>(&self) -> anyhow::Result<ToolRegistry> {
        let ctx = self.get_config_ctx();
        let tools_cfg = prepare_custom_tool_specs(self.inner.data_home.db_pool(), &ctx).await?;
        let mut tools = ToolRegistry::default();
        let builtin_base_tools =
            crate::tools::base::create_base_tools(self.inner.workspace.as_path());
        if let Err(e) = tools.merge(builtin_base_tools) {
            crate::error!("error merge tools: {}", e);
        }
        let builtin_ext_tools = self
            .create_builtin_ext_tools_main()
            .unwrap_or_else(|_| vec![]);
        if let Err(e) = tools.merge(builtin_ext_tools) {
            crate::error!("merge tools failed: {}", e);
        }
        let cfg_tools = self
            .create_custom_tools(tools_cfg.as_slice(), AgentKind::Main)
            .await?;
        if let Err(e) = tools.merge(cfg_tools) {
            crate::error!("merge tools failed: {}", e);
        }
        let mcp_tools = self
            .inner
            .mcp_manager
            .fetch_tools(self.inner.session_id.as_str(), vec![AgentKind::Main])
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
        let tools_cfg = prepare_custom_tool_specs(self.inner.data_home.db_pool(), &ctx).await?;
        let mut tools = ToolRegistry::default();
        let builtin_base_tools =
            crate::tools::base::create_base_tools(self.inner.workspace.as_path());
        if let Err(e) = tools.merge(builtin_base_tools) {
            crate::error!("error merge tools: {}", e);
        }
        let builtin_ext_tools = self
            .create_builtin_ext_tools_sub()
            .unwrap_or_else(|_| vec![]);
        if let Err(e) = tools.merge(builtin_ext_tools) {
            crate::error!("merge tools failed: {}", e);
        }
        let cfg_tools = self
            .create_custom_tools(tools_cfg.as_slice(), AgentKind::Sub)
            .await?;
        if let Err(e) = tools.merge(cfg_tools) {
            crate::error!("merge tools failed: {}", e);
        }
        let mcp_tools = self
            .inner
            .mcp_manager
            .fetch_tools(self.inner.session_id.as_str(), vec![AgentKind::Sub])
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
        let mut base_tools = Vec::new();
        base_tools.push(crate::tools::base::current_time::make(
            &self.inner.workspace,
        ));
        base_tools.push(crate::tools::base::list_files::make(&self.inner.workspace));
        base_tools.push(crate::tools::base::glob::make(&self.inner.workspace));
        base_tools.push(crate::tools::base::read_file::make(&self.inner.workspace));
        base_tools.push(crate::tools::base::shell_command::make(
            &self.inner.workspace,
        ));
        base_tools.push(crate::tools::base::search::make(&self.inner.workspace));
        base_tools.push(conversation::search::make(
            self.inner.session_id.clone(),
            self.inner.data_home.clone(),
        ));
        if let Err(e) = tools.merge(base_tools) {
            crate::error!("error merge tools: {}", e);
        }
        let mcp_tools = self
            .inner
            .mcp_manager
            .fetch_tools(self.inner.session_id.as_str(), vec![AgentKind::Recovery])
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
            exe_dir: current_exe_dir().unwrap_or(PathBuf::new()),
            data_home: self.inner.data_home.root().to_path_buf(),
            tools_dir: self.inner.data_home.tools_dir().to_path_buf(),
            session_dir: self.inner.session_store.root().to_path_buf(),
            workspace: self.inner.workspace.clone(),
        }
    }

    async fn create_custom_tools<'a>(
        &self,
        tool_specs: &[InstalledTool],
        agent_kind: AgentKind,
    ) -> anyhow::Result<Vec<ToolSpec>> {
        let mut tools = vec![];
        let tool_policy = session_resource::load_policy(
            self.inner.data_home.db_pool(),
            self.inner.session_id.as_str(),
            SessionResourceKind::Tool,
        )
        .await?;
        for entry in tool_specs {
            if !tool_policy.allows(&entry.manifest.id) {
                continue;
            }
            if !entry.registration.allowed_agent_kinds.contains(&agent_kind) {
                continue;
            }
            match entry.manifest.spec.clone() {
                ToolSpecCfg::Command(cfg) => {
                    let tool = match configured::load_tools::command_tool(
                        self.get_config_ctx(),
                        entry.manifest.name.clone(),
                        entry.manifest.description.clone(),
                        cfg,
                        PathBuf::from(&entry.registration.home_dir),
                    ) {
                        Ok(a) => a,
                        Err(e) => {
                            crate::error!("{e}");
                            continue;
                        }
                    };
                    tools.push(tool);
                }
            }
        }
        Ok(tools)
    }
    fn create_subagent_tool(&self) -> ToolSpec {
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

    fn create_builtin_ext_tools_main(&self) -> anyhow::Result<Vec<ToolSpec>> {
        let mut tools = vec![
            self.create_subagent_tool(),
            conversation::search::make(self.inner.session_id.clone(), self.inner.data_home.clone()),
        ];
        match pfs::create_terminal_tool(self.inner.pfs.clone()) {
            Ok(tool) => tools.push(tool),
            Err(e) => {
                crate::error!("create terminal tool failed: {}", e);
            }
        }
        match crate::tools::computer_control::create_computer_control_tool() {
            Ok(tool) => tools.push(tool),
            Err(e) => {
                crate::error!("create computer_control failed: {}", e);
            }
        }
        match crate::tools::websearch::create_websearch_tool(None) {
            Ok(tool) => tools.push(tool),
            Err(e) => {
                crate::error!("create websearch_tool failed: {}", e);
            }
        }
        Ok(tools)
    }

    fn create_builtin_ext_tools_sub(&self) -> anyhow::Result<Vec<ToolSpec>> {
        let mut tools = vec![conversation::search::make(
            self.inner.session_id.clone(),
            self.inner.data_home.clone(),
        )];
        match pfs::create_terminal_tool(self.inner.pfs.clone()) {
            Ok(tool) => tools.push(tool),
            Err(e) => {
                crate::error!("create terminal tool failed: {}", e);
            }
        }
        match crate::tools::computer_control::create_computer_control_tool() {
            Ok(tool) => tools.push(tool),
            Err(e) => {
                crate::error!("create computer_control failed: {}", e);
            }
        }
        match crate::tools::websearch::create_websearch_tool(None) {
            Ok(tool) => tools.push(tool),
            Err(e) => {
                crate::error!("create websearch_tool failed: {}", e);
            }
        }
        Ok(tools)
    }
}
