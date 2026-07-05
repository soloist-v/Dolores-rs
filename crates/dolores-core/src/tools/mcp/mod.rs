mod binding;
mod client;
mod manager;
mod render;
mod utils;

pub(crate) use manager::McpManager;

// pub async fn create_mcp_tools(
//     pool: SqlitePool,
//     manager: &McpManager,
//     template_context: &ConfigTemplateContext,
// ) -> Result<Vec<ToolSpec>> {
//     if config.servers.is_empty() {
//         return Ok(Vec::new());
//     }
//     let mut servers = Vec::new();
//     for name in &config.servers {
//         match McpServerData::get_mcp_server_by_name(&pool, name).await {
//             Ok(Some(server)) => match render_server_templates(server, template_context) {
//                 Ok(server) => servers.push(server),
//                 Err(exc) => {
//                     tracing::warn!(
//                         "skipping MCP server {} template render: {exc:#}",
//                         name.trim()
//                     )
//                 }
//             },
//             Ok(None) => tracing::warn!("configured MCP server not found: {}", name.trim()),
//             Err(exc) => tracing::warn!("failed to load MCP server {}: {exc:#}", name.trim()),
//         }
//     }
//     let manager = McpManager::connect(servers).await?;
//     manager.list_tools().await
// }
