// use crate::tools::ToolRegistry;
// use crate::tools::base::create_base_tools;
// use crate::tools::configured::{
//     LoadToolContext, load_configured_tool_specs, load_configured_tools,
// };
// use crate::tools::mcp::create_mcp_tools;
// use crate::tools::subagent;
//
// pub async fn create_sub_tools<'a>(ctx: &'a LoadToolContext<'a>) -> anyhow::Result<ToolRegistry> {
//     let tools_cfg =
//         load_configured_tool_specs(ctx.config_context.clone(), crate::config::TOOLS_DIRS).await?;
//     let tools_cfg = tools_cfg
//         .into_iter()
//         .filter(|a| a.name() != subagent::NAME)
//         .collect::<Vec<_>>();
//     let mut tools = load_configured_tools(ctx, tools_cfg.as_slice()).await?;
//     if let Err(e) = tools.merge(create_base_tools(ctx.workspace_path)) {
//         crate::error!("error merge tools: {}", e);
//     }
//     let mcp_tools = create_mcp_tools(ctx.data_home.db_pool(), &ctx.config_context).await;
//     if let Err(e) = tools.merge(mcp_tools) {
//         crate::error!("error adding tools: {}", e);
//     }
//     Ok(tools)
// }
