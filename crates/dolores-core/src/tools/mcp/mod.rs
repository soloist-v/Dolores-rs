mod binding;
mod client;
mod manager;
mod utils;

use crate::config::ConfigTemplateContext;
use crate::database::model::McpServerData;
use crate::service::session_resource::{self, SessionResourceKind};
pub use manager::McpManager;
use sqlx::SqlitePool;

pub async fn get_mcp_servers(
    pool: &SqlitePool,
    ctx: &ConfigTemplateContext,
    session_id: &str,
) -> Vec<McpServerData> {
    let mut mcp_servers = McpServerData::all(pool).await.unwrap_or_else(|e| {
        crate::error!("McpServerData::all error: {}", e);
        Vec::new()
    });
    let policy = session_resource::load_policy(pool, session_id, SessionResourceKind::McpServer)
        .await
        .unwrap_or_else(|error| {
            crate::error!("failed to load MCP rules for session {session_id}: {error}");
            Default::default()
        });
    mcp_servers.retain(|server| server.enabled && policy.allows(&server.id));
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
        if let Some(command) = server.command.as_deref() {
            let runtime_root = ctx.data_home.join("runtimes").join("node");
            if let Some(resolved) = fnm::resolve_node_command(runtime_root, command) {
                server.command = Some(resolved.to_string_lossy().to_string());
            }
        }
    }
    mcp_servers
}
