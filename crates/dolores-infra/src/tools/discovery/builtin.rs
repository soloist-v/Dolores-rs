use super::catalog::{builtin_catalog_tool, builtin_catalog_tools};
use crate::database::model::GlobalToolCatalogData;
use crate::storage::DataHome;
use crate::tools::mcp::{McpRuntime, create_mcp_resource_tools};
use crate::tools::new_context;
use crate::tools::{
    ToolOrigin, ToolView, create_multimodal_context_tools, create_request_user_input_tool,
    create_update_plan_tool,
};

pub fn build_builtin_catalog(data_home: &DataHome) -> anyhow::Result<Vec<GlobalToolCatalogData>> {
    let workspace = data_home.test_dir().workspace();
    let mut registry = ToolView::default();
    registry.merge(crate::tools::base::create_base_tools(workspace, data_home, None)?)?;
    registry.register(crate::tools::conversation::search::make(data_home.clone()))?;
    if let Ok(tool) = crate::tools::computer_control::create_computer_control_tool() {
        registry.register(tool)?;
    }
    if let Ok(tool) = crate::tools::websearch::create_websearch_tool(None) {
        registry.register(tool)?;
    }
    registry.merge(create_mcp_resource_tools(McpRuntime::default()))?;
    registry.register(new_context::create_new_context_tool())?;
    registry.register(create_request_user_input_tool())?;
    registry.register(create_update_plan_tool())?;
    registry.merge(create_multimodal_context_tools())?;

    let mut catalog = builtin_catalog_tools(&registry);
    catalog.push(builtin_catalog_tool(
        ToolOrigin::BuiltIn {
            tool_name: crate::tools::browser::NAME.into(),
        },
        crate::tools::browser::catalog_schema(),
        "browser",
        "🌐",
        Vec::new(),
    ));
    catalog.push(builtin_catalog_tool(
        ToolOrigin::BuiltIn {
            tool_name: crate::tools::agent::NAME.to_string(),
        },
        crate::tools::agent::catalog_schema(),
        crate::tools::agent::TOOLSET,
        crate::tools::agent::EMOJI,
        Vec::new(),
    ));
    catalog.push(builtin_catalog_tool(
        ToolOrigin::BuiltIn {
            tool_name: crate::tools::mcp::management::NAME.to_string(),
        },
        crate::tools::mcp::management::catalog_schema(),
        "mcp_management",
        "🔌",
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
        assert!(names.contains("agent"));
        assert!(names.contains("terminal"));
        assert!(names.contains("mcp"));
        assert!(names.contains("request_user_input"));
        assert!(names.contains(new_context::NAME));
        assert!(names.contains("view_image"));
    }
}
