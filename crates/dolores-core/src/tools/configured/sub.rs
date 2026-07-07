use crate::tools::ToolRegistry;
use crate::tools::base::create_base_tools;
use crate::tools::configured::{
    LoadToolContext, load_configured_tool_specs, load_configured_tools,
};
use crate::tools::subagent;

pub async fn create_sub_tools<'a>(ctx: &'a LoadToolContext<'a>) -> anyhow::Result<ToolRegistry> {
    let tools_cfg =
        load_configured_tool_specs(ctx.config_context.clone(), crate::config::TOOLS_DIRS).await?;
    let tools_cfg = tools_cfg
        .into_iter()
        .filter(|a| a.name() != subagent::NAME)
        .collect::<Vec<_>>();
    let mut tools = load_configured_tools(ctx, tools_cfg.as_slice()).await?;
    let mcp_tools = match ctx.mcp_manager.as_ref() {
        None => {
            vec![]
        }
        Some(a) => a.get_tools().await.unwrap_or_else(|_| Vec::new()),
    };
    if let Err(e) = tools.merge(mcp_tools) {
        crate::error!("error merge tools: {}", e);
    }
    if let Err(e) = tools.merge(create_base_tools(ctx.workspace_path)) {
        crate::error!("error merge tools: {}", e);
    }
    Ok(tools)
}
