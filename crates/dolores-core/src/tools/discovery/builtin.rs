use super::catalog::{builtin_catalog_tool, builtin_catalog_tools};
use crate::context::AgentContext;
use crate::database::model::GlobalToolCatalogData;
use crate::storage::DataHome;
use crate::tools::context_reset;
use crate::tools::mcp::{McpSessionRuntime, create_mcp_resource_tools};
use crate::tools::{
    AgentInputRequestStore, ToolOrigin, ToolRegistry, create_multimodal_context_tools,
    create_request_user_input_tool, create_update_plan_tool,
};
use parking_lot::Mutex;
use std::sync::Arc;

pub fn build_builtin_catalog(data_home: &DataHome) -> anyhow::Result<Vec<GlobalToolCatalogData>> {
    let workspace = data_home.test_dir().workspace();
    let mut registry = ToolRegistry::default();
    registry.merge(crate::tools::base::create_base_tools(workspace))?;
    registry.register(crate::tools::conversation::search::make(
        "__catalog__".to_string(),
        data_home.clone(),
    ))?;
    if let Ok(tool) = crate::tools::computer_control::create_computer_control_tool() {
        registry.register(tool)?;
    }
    if let Ok(tool) = crate::tools::websearch::create_websearch_tool(None) {
        registry.register(tool)?;
    }
    registry.merge(create_mcp_resource_tools(McpSessionRuntime::default()))?;
    registry.register(context_reset::create_reset_context_tool())?;
    registry.register(create_request_user_input_tool(AgentInputRequestStore::new(
        data_home.db_pool().clone(),
        Arc::<str>::from("__catalog__"),
    )))?;
    registry.register(create_update_plan_tool(
        data_home.db_pool().clone(),
        "__catalog__",
    ))?;
    let context = Arc::new(Mutex::new(AgentContext::new(
        "catalog",
        "",
        Vec::new(),
        workspace,
        Vec::new(),
    )));
    registry.merge(create_multimodal_context_tools(context))?;

    let mut catalog = builtin_catalog_tools(&registry);
    catalog.push(builtin_catalog_tool(
        ToolOrigin::BuiltIn {
            tool_name: crate::tools::subagent::NAME.to_string(),
        },
        crate::tools::subagent::catalog_schema(),
        crate::tools::subagent::TOOLSET,
        crate::tools::subagent::EMOJI,
        Vec::new(),
    ));
    catalog.push(builtin_catalog_tool(
        ToolOrigin::BuiltIn {
            tool_name: super::tool::NAME.to_string(),
        },
        super::tool::catalog_schema(),
        super::tool::TOOLSET,
        super::tool::EMOJI,
        Vec::new(),
    ));
    catalog.push(builtin_catalog_tool(
        ToolOrigin::BuiltIn {
            tool_name: crate::tools::pfs::NAME.to_string(),
        },
        crate::tools::pfs::catalog_schema(),
        crate::tools::pfs::TOOLSET,
        crate::tools::pfs::EMOJI,
        Vec::new(),
    ));
    catalog.sort_by(|left, right| left.remote_name.cmp(&right.remote_name));
    Ok(catalog)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn startup_catalog_contains_runtime_dependent_builtin_tools() {
        let temp = tempfile::tempdir().unwrap();
        let data_home = DataHome::open(temp.path()).await.unwrap();
        let catalog = build_builtin_catalog(&data_home).unwrap();
        let names = catalog
            .iter()
            .map(|tool| tool.remote_name.as_str())
            .collect::<std::collections::BTreeSet<_>>();

        assert!(names.contains("read_file"));
        assert!(names.contains("subagent"));
        assert!(names.contains("terminal"));
        assert!(names.contains("tool_discovery"));
        assert!(names.contains("request_user_input"));
        assert!(names.contains("view_image"));
    }
}
