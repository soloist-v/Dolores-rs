mod builder;

use crate::agent::AgentManager;
use crate::config::ConfigTemplateContext;
use crate::database::model::{AgentKind, SessionData, Table, WorkspaceKind};
use crate::storage::{DataHome, SessionStore};
use crate::tools::context_reset;
use crate::tools::discovery::{GlobalToolCatalogStore, ToolDiscovery};
use crate::tools::mcp::{
    McpManager, McpSessionRuntime, create_mcp_resource_tools, get_mcp_servers,
};
use crate::tools::pfs::PfsToolRuntime;
use crate::tools::subagent::create_subagent_tool;
use crate::tools::{
    AgentInputRequestStore, ToolRegistry, conversation, create_request_user_input_tool,
    create_update_plan_tool, pfs, subagent,
};
use std::path::PathBuf;
use std::sync::Arc;

use crate::tools::core::handler::ToolHandler;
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
    project_id: Option<String>,
    agent_manager: AgentManager,
    session_store: SessionStore,
    data_home: DataHome,
    pfs: PfsToolRuntime,
    mcp_manager: McpManager,
    tool_catalog: GlobalToolCatalogStore,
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
            mcp_servers_dir: opt.data_home.mcp_servers_dir().to_path_buf(),
            session_dir: sess_store.root().to_path_buf(),
            workspace: workspace.clone(),
        };
        let mcp_servers =
            get_mcp_servers(opt.data_home.db_pool(), &ctx, sess_store.session_id()).await;
        let mcp_manager = McpManager::new(mcp_servers, ctx, opt.data_home.db_pool().clone());
        let tool_catalog = GlobalToolCatalogStore::new(opt.data_home.db_pool().clone());
        tool_catalog
            .sync_servers(mcp_manager.installed_servers())
            .await?;
        Ok(Self {
            inner: Arc::new(Inner {
                session_id: opt.session_id,
                workspace,
                workspace_kind: sess_data.workspace_kind,
                project_id: sess_data.project_id,
                agent_manager: opt.agent_manager,
                session_store: sess_store,
                data_home: opt.data_home,
                pfs,
                mcp_manager,
                tool_catalog,
            }),
        })
    }
}

impl ToolSet {
    pub async fn create_tools(&self, agent_kind: AgentKind) -> anyhow::Result<ToolRegistry> {
        let mcp_runtime = McpSessionRuntime::default();
        let mut tools = match agent_kind {
            AgentKind::Main => {
                self.create_main_tools_with_runtime(mcp_runtime.clone())
                    .await
            }
            AgentKind::Sub => {
                self.create_sub_tools_with_runtime(mcp_runtime.clone())
                    .await
            }
            AgentKind::Recovery => {
                self.create_recovery_tools_with_runtime(mcp_runtime.clone())
                    .await
            }
        }?;
        tools.merge(create_mcp_resource_tools(mcp_runtime))?;
        if !matches!(agent_kind, AgentKind::Recovery) {
            tools.register(context_reset::create_reset_context_tool())?;
        }
        tools.register(create_request_user_input_tool(AgentInputRequestStore::new(
            self.inner.session_store.conversation_pool().clone(),
            Arc::<str>::from(self.inner.session_id.as_str()),
        )))?;
        tools.register(create_update_plan_tool(
            self.inner.session_store.conversation_pool().clone(),
            self.inner.session_id.clone(),
        ))?;
        Ok(tools)
    }

    pub async fn create_main_tools<'a>(&self) -> anyhow::Result<ToolRegistry> {
        self.create_main_tools_with_runtime(McpSessionRuntime::default())
            .await
    }

    async fn create_main_tools_with_runtime(
        &self,
        runtime: McpSessionRuntime,
    ) -> anyhow::Result<ToolRegistry> {
        let mut tools = ToolRegistry::default();
        let builtin_base_tools =
            crate::tools::base::create_base_tools(self.inner.workspace.as_path());
        tools.merge(builtin_base_tools)?;
        let builtin_ext_tools = self
            .create_builtin_ext_tools_main()
            .unwrap_or_else(|_| vec![]);
        tools.merge(builtin_ext_tools)?;
        tools.register(self.create_tool_discovery(AgentKind::Main, runtime))?;
        Ok(tools)
    }

    pub async fn create_sub_tools(&self) -> anyhow::Result<ToolRegistry> {
        self.create_sub_tools_with_runtime(McpSessionRuntime::default())
            .await
    }

    async fn create_sub_tools_with_runtime(
        &self,
        runtime: McpSessionRuntime,
    ) -> anyhow::Result<ToolRegistry> {
        let mut tools = ToolRegistry::default();
        let builtin_base_tools =
            crate::tools::base::create_base_tools(self.inner.workspace.as_path());
        tools.merge(builtin_base_tools)?;
        let builtin_ext_tools = self
            .create_builtin_ext_tools_sub()
            .unwrap_or_else(|_| vec![]);
        tools.merge(builtin_ext_tools)?;
        tools.register(self.create_tool_discovery(AgentKind::Sub, runtime))?;
        Ok(tools)
    }

    pub async fn create_recovery_tools(&self) -> anyhow::Result<ToolRegistry> {
        self.create_recovery_tools_with_runtime(McpSessionRuntime::default())
            .await
    }

    async fn create_recovery_tools_with_runtime(
        &self,
        runtime: McpSessionRuntime,
    ) -> anyhow::Result<ToolRegistry> {
        let mut tools = ToolRegistry::default();
        let mut base_tools = Vec::new();
        base_tools.push(crate::tools::base::current_time::make());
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
        tools.merge(base_tools)?;
        tools.register(self.create_tool_discovery(AgentKind::Recovery, runtime))?;
        Ok(tools)
    }

    fn create_tool_discovery(
        &self,
        agent_kind: AgentKind,
        runtime: McpSessionRuntime,
    ) -> Box<dyn ToolHandler> {
        Box::new(ToolDiscovery::new(
            self.inner.mcp_manager.clone(),
            runtime,
            self.inner.tool_catalog.clone(),
            self.inner.session_store.conversation_pool().clone(),
            agent_kind,
        ))
    }

    fn get_config_ctx(&self) -> ConfigTemplateContext {
        ConfigTemplateContext {
            exe_dir: current_exe_dir().unwrap_or(PathBuf::new()),
            data_home: self.inner.data_home.root().to_path_buf(),
            mcp_servers_dir: self.inner.data_home.mcp_servers_dir().to_path_buf(),
            session_dir: self.inner.session_store.root().to_path_buf(),
            workspace: self.inner.workspace.clone(),
        }
    }

    fn create_subagent_tool(&self) -> Box<dyn ToolHandler> {
        let runtime = subagent::SubAgentToolRuntime {
            workspace_path: self.inner.workspace.to_path_buf(),
            workspace_kind: self.inner.workspace_kind,
            project_id: self.inner.project_id.clone(),
            parent_sess_id: self.inner.session_store.session_id().to_string(),
            data_home: self.inner.data_home.clone(),
            agent_manager: self.inner.agent_manager.clone(),
            pfs_runtime: self.inner.pfs.clone(),
            toolset: self.clone(),
        };
        create_subagent_tool(runtime)
    }

    fn create_builtin_ext_tools_main(&self) -> anyhow::Result<Vec<Box<dyn ToolHandler>>> {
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

    fn create_builtin_ext_tools_sub(&self) -> anyhow::Result<Vec<Box<dyn ToolHandler>>> {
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
