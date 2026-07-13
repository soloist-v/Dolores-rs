mod binding;
mod client;
mod manager;
mod render;
mod utils;

use crate::config::ConfigTemplateContext;
use crate::database::model::McpServerData;
use crate::tools::ToolSpec;
pub(crate) use manager::McpManager;
use sqlx::SqlitePool;

pub(crate) async fn create_mcp_tools(
    pool: &SqlitePool,
    ctx: &ConfigTemplateContext,
) -> Vec<ToolSpec> {
    let mut mcp_servers = match McpServerData::all(pool).await {
        Ok(a) => a,
        Err(e) => {
            crate::error!("McpServerData::all error: {}", e);
            Vec::new()
        }
    };
    crate::info!("McpServers: {:?}", &mcp_servers);
    for server in mcp_servers.iter_mut() {
        if let Some(cwd) = server.cwd.take() {
            server.cwd = Some(ctx.render(cwd.as_str()).unwrap_or(cwd));
        }
        if let Some(command) = server.command.take() {
            server.command = Some(ctx.render(command.as_str()).unwrap_or(command));
        }
        let args = std::mem::take(&mut server.args);
        server.args = ctx.render_all(args.iter()).unwrap_or(args);
    }
    match McpManager::connect(mcp_servers).await {
        Ok(manager) => match manager.get_tools().await {
            Ok(ts) => {
                return ts;
            }
            Err(e) => {
                crate::error!("McpManager::get_tools error: {}", e);
            }
        },
        Err(e) => {
            crate::error!("Failed to connect to MCP servers: {}", e);
        }
    };
    vec![]
}
