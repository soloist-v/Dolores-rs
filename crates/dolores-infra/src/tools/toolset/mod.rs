mod builder;
use crate::{
    config::ConfigTemplateContext,
    database::model::{SessionData, Table},
    tools::{
        Scope, Tool, ToolRuntimeOwner,
        discovery::GlobalToolCatalogStore,
        mcp::{McpManager, McpRuntime, McpManagement},
    },
    utils::paths::current_exe_dir,
};
pub use builder::ToolSetBuilder;
use std::{path::PathBuf, sync::Arc};

/// Root assembly is deliberately not Clone. Descendants accept a forked Scope.
pub struct AgentTools {
    pub scope: Arc<Scope>,
    pub(crate) owner: Option<ToolRuntimeOwner>,
}
impl AgentTools {
    pub fn inherited(scope: Arc<Scope>) -> Self {
        Self { scope, owner: None }
    }
}

pub struct ToolSet;
impl ToolSet {
    pub async fn create(opt: ToolSetBuilder) -> anyhow::Result<AgentTools> {
        let session = opt.data_home.open_session(&opt.session_id).await?;
        let data = SessionData::find_by_id(opt.data_home.db_pool(), &opt.session_id).await?;
        let workspace = PathBuf::from(&data.workspace_path);
        let context = ConfigTemplateContext {
            runtime_dir: opt.runtimes.root.clone(),
            exe_dir: current_exe_dir().unwrap_or_default(),
            data_home: opt.data_home.root().into(),
            mcp_servers_dir: opt.data_home.mcp_servers_dir().into(),
            session_dir: session.root().into(),
            workspace: workspace.clone(),
        };
        let servers =
            crate::tools::mcp::get_mcp_servers(opt.data_home.db_pool(), &context, &opt.session_id)
                .await?;
        let manager = McpManager::new(servers, context, opt.data_home.db_pool().clone())?;
        let catalog = GlobalToolCatalogStore::new(opt.data_home.db_pool().clone());
        catalog.sync_servers(&manager.installed_servers()).await?;
        let runtime = McpRuntime::default();
        let mut tools = crate::tools::base::create_base_tools_with_runtimes(&workspace, &opt.data_home, Some(session.clone()), opt.runtimes.clone())?;
        tools.push(
            opt.browser
                .tool(&opt.session_id, session.root().join("browser"))?,
        );
        tools.push(McpManagement::new(manager, runtime.clone()).into_tool());
        tools.extend(crate::tools::mcp::create_mcp_resource_tools(runtime));
        tools.extend(crate::tools::create_multimodal_context_tools());
        tools.push(crate::tools::new_context::create_new_context_tool());
        tools.push(crate::tools::create_request_user_input_tool());
        tools.push(crate::tools::create_update_plan_tool());
        tools.push(crate::tools::conversation::search::make(
            opt.data_home.clone(),
        ));
        tools.push(crate::tools::agent::create_agent_tool(
            crate::tools::agent::AgentToolRuntime {
                workspace_path: workspace.clone(),
                workspace_kind: data.workspace_kind,
                project_id: data.project_id,
                data_home: opt.data_home.clone(),
                agent_manager: opt.agent_manager.downgrade(),
            },
        ));
        let pfs = crate::tools::resource::ResourceHandle::new(
            "pfs",
            crate::tools::pfs::PfsResource {
                runtimes: opt.runtimes,
                workspace,
                process_dir: session.processes_dir().into(),
            },
        );
        tools.push(crate::tools::pfs::create_terminal_tool(pfs)?);
        tools.push(crate::tools::create_computer_control_tool()?);
        tools.push(crate::tools::create_websearch_tool(None)?);
        tools.push(Tool::provider(
            crate::tools::ToolMetadata::new(
                crate::tools::ToolSchema {
                    name: "provider_web_search".into(),
                    description: "Search the web using the model provider".into(),
                    parameters: serde_json::json!({"type": "object", "properties": {}}),
                    strict: None,
                },
                "search",
            ),
            crate::tools::ProviderCapability::WebSearch {
                options: serde_json::json!({}),
            },
        ));
        let tools: Vec<Arc<Tool>> = tools.into_iter().map(Arc::new).collect();
        let scope = Scope::root(session, tools)?;
        scope.view.lock().disable(crate::tools::new_context::NAME);
        let owner = ToolRuntimeOwner::new(scope.domain.clone());
        Ok(AgentTools {
            scope,
            owner: Some(owner),
        })
    }
}
