mod binding;
mod client;
mod command;
mod manager;
mod resolver;
mod resources;
mod runtime;
mod utils;

use crate::config::ConfigTemplateContext;
use crate::database::model::{InstalledMcpServer, McpServerManifest, McpServerRegistration};
use crate::session::resource::{self as session_resource, SessionResourceKind};
pub use manager::{DiscoveredMcpServer, DiscoveredMcpTool, McpManager};
pub use resources::create_mcp_resource_tools;
pub use runtime::McpSessionRuntime;
use sqlx::SqlitePool;

pub async fn get_mcp_servers(
    pool: &SqlitePool,
    context: &ConfigTemplateContext,
    session_id: &str,
) -> Vec<InstalledMcpServer> {
    let registrations = McpServerRegistration::all(pool)
        .await
        .unwrap_or_else(|error| {
            crate::error!("failed to load MCP registrations: {error:#}");
            Vec::new()
        });
    let policy = session_resource::load_policy(pool, session_id, SessionResourceKind::McpServer)
        .await
        .unwrap_or_else(|error| {
            crate::error!("failed to load MCP rules for session {session_id}: {error}");
            Default::default()
        });

    let mut servers = Vec::new();
    for registration in registrations
        .into_iter()
        .filter(|server| server.enabled && policy.allows(&server.id))
    {
        let home_dir =
            match registration.resolve_home_dir(&context.data_home, &context.mcp_servers_dir) {
                Ok(home_dir) => home_dir,
                Err(error) => {
                    crate::error!("invalid MCP registration {}: {error:#}", registration.id);
                    continue;
                }
            };
        let manifest = match McpServerManifest::load(&home_dir).await {
            Ok(manifest) => manifest,
            Err(error) => {
                crate::error!("failed to load MCP server {}: {error:#}", registration.id);
                continue;
            }
        };
        if manifest.id != registration.id {
            crate::error!(
                "MCP manifest id mismatch in {}: registration={:?}, manifest={:?}",
                home_dir.display(),
                registration.id,
                manifest.id
            );
            continue;
        }
        servers.push(InstalledMcpServer {
            manifest,
            registration,
        });
    }
    servers
}
