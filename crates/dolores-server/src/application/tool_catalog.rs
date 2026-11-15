use dolores_infra::config::ConfigTemplateContext;
use dolores_infra::database::model::{
    InstalledMcpServer, McpServerManifest, McpServerRegistration, Table,
};
use dolores_infra::events::notify::{ServiceNotification, service_notify};
use dolores_infra::global::GlobalContext;
use dolores_infra::storage::DataHome;
use dolores_infra::tools::discovery::{
    GlobalToolCatalogStore, ServerToolCatalogUpdate, build_builtin_catalog,
    catalog_tools_from_discovered, server_config_hash,
};
use dolores_infra::tools::mcp::McpManager;
use dolores_infra::utils::paths::current_exe_dir;
use futures_util::stream::{self, StreamExt};
use std::path::PathBuf;

const MAX_CONCURRENT_MCP_REFRESHES: usize = 4;
const REFRESH_SESSION_ID: &str = "tool-catalog-refresh";

pub(super) fn spawn_tool_catalog_refresh(
    ctx: GlobalContext,
    probe_scope: std::sync::Arc<dolores_infra::tools::Scope>,
    mut requests: tokio::sync::watch::Receiver<()>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        refresh_builtin_catalog(&ctx).await;
        loop {
            // Coalesce requests, but refresh again if the environment changes
            // while discovery is running.
            requests.borrow_and_update();
            refresh_mcp_catalog(&ctx, probe_scope.clone()).await;
            if requests.changed().await.is_err() {
                break;
            }
        }
    })
}

async fn refresh_builtin_catalog(ctx: &GlobalContext) {
    let catalog = GlobalToolCatalogStore::new(ctx.data_home().db_pool().clone());
    let tools = match build_builtin_catalog(ctx.data_home()) {
        Ok(tools) => tools,
        Err(error) => {
            dolores_infra::error!("failed to build builtin tool catalog: {error:#}");
            return;
        }
    };
    match catalog.replace_builtin_tools(&tools).await {
        Ok(Some(generation)) => notify_directory("__builtin__", generation),
        Ok(None) => {}
        Err(error) => dolores_infra::error!("failed to update builtin tool catalog: {error:#}"),
    }
}

async fn refresh_mcp_catalog(
    ctx: &GlobalContext,
    probe_scope: std::sync::Arc<dolores_infra::tools::Scope>,
) {
    let data_home = ctx.data_home().clone();
    let catalog = GlobalToolCatalogStore::new(data_home.db_pool().clone());
    let registrations = match McpServerRegistration::all(data_home.db_pool()).await {
        Ok(registrations) => registrations,
        Err(error) => {
            dolores_infra::error!("failed to load MCP servers for catalog refresh: {error:#}");
            return;
        }
    };
    let mut enabled_servers = Vec::new();
    for registration in registrations {
        let server_id = registration.id.clone();
        let installed = match load_installed_server(&data_home, registration).await {
            Ok(installed) => installed,
            Err(error) => {
                dolores_infra::error!(
                    "failed to load MCP server {server_id} for catalog refresh: {error:#}"
                );
                let _ = catalog
                    .record_server_error(&server_id, &error.to_string())
                    .await;
                continue;
            }
        };
        match catalog.sync_server(&installed).await {
            Ok(Some(generation)) => notify_directory(&server_id, generation),
            Ok(None) => {}
            Err(error) => {
                dolores_infra::error!("failed to sync MCP server {server_id} metadata: {error:#}");
                continue;
            }
        }
        if installed.registration.enabled {
            enabled_servers.push(installed);
        }
    }
    if enabled_servers.is_empty() {
        return;
    }

    let context = ConfigTemplateContext {
        runtime_dir: ctx.runtimes().root,
        exe_dir: current_exe_dir().unwrap_or(PathBuf::new()),
        data_home: data_home.root().to_path_buf(),
        mcp_servers_dir: data_home.mcp_servers_dir().to_path_buf(),
        session_dir: data_home.test_dir().session().to_path_buf(),
        workspace: data_home.test_dir().workspace().to_path_buf(),
    };
    let manager = match McpManager::new(enabled_servers.clone(),context,data_home.db_pool().clone()) {
        Ok(manager) => manager.with_probe_scope(probe_scope),
        Err(error) => { dolores_infra::error!("invalid MCP catalogue definitions: {error:#}"); return; }
    };
    stream::iter(enabled_servers)
        .for_each_concurrent(MAX_CONCURRENT_MCP_REFRESHES, |installed| {
            let catalog = catalog.clone();
            let data_home = data_home.clone();
            let manager = manager.clone();
            async move {
                refresh_one_mcp_server(&data_home, &catalog, &manager, installed).await;
            }
        })
        .await;
}

async fn refresh_one_mcp_server(
    data_home: &DataHome,
    catalog: &GlobalToolCatalogStore,
    manager: &McpManager,
    installed: InstalledMcpServer,
) {
    let server_id = installed.registration.id.clone();
    let discovered = match manager
        .discover_server_for_catalog(REFRESH_SESSION_ID, &server_id)
        .await
    {
        Ok(discovered) => discovered,
        Err(error) => {
            let _ = catalog
                .record_server_error(&server_id, &error.to_string())
                .await;
            if let Ok(generation) = catalog.generation().await {
                notify_directory(&server_id, generation);
            }
            dolores_infra::error!("failed to refresh MCP server {server_id}: {error:#}");
            return;
        }
    };

    let expected_hash = match server_config_hash(&discovered.installed) {
        Ok(hash) => hash,
        Err(error) => {
            dolores_infra::error!("failed to hash MCP server {server_id}: {error:#}");
            return;
        }
    };
    let current = match McpServerRegistration::find_by_id(data_home.db_pool(), &server_id).await {
        Ok(registration) => load_installed_server(data_home, registration).await,
        Err(error) => Err(error),
    };
    let current_hash = match current.and_then(|server| server_config_hash(&server)) {
        Ok(hash) => hash,
        Err(error) => {
            dolores_infra::error!("failed to revalidate MCP server {server_id}: {error:#}");
            return;
        }
    };
    if current_hash != expected_hash {
        dolores_infra::info!("discarding stale MCP catalog refresh for {server_id}");
        return;
    }

    let tools = catalog_tools_from_discovered(&discovered);
    match catalog
        .replace_server_tools_if_current(&discovered.installed, &tools)
        .await
    {
        Ok(ServerToolCatalogUpdate::Changed(generation)) => {
            notify_directory(&server_id, generation)
        }
        Ok(ServerToolCatalogUpdate::Unchanged) => {}
        Ok(ServerToolCatalogUpdate::Stale) => {
            dolores_infra::info!("discarding stale MCP catalog write for {server_id}")
        }
        Err(error) => {
            dolores_infra::error!("failed to update MCP server {server_id} catalog: {error:#}")
        }
    }
}

async fn load_installed_server(
    data_home: &DataHome,
    registration: McpServerRegistration,
) -> anyhow::Result<InstalledMcpServer> {
    let home = registration.resolve_home_dir(data_home.root(), data_home.mcp_servers_dir())?;
    let metadata = tokio::fs::symlink_metadata(&home).await?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        anyhow::bail!(
            "MCP server home must be a real directory: {}",
            home.display()
        );
    }
    let manifest = McpServerManifest::load(&home).await?;
    if manifest.id != registration.id {
        anyhow::bail!(
            "MCP manifest id mismatch in {}: registration={:?}, manifest={:?}",
            home.display(),
            registration.id,
            manifest.id
        );
    }
    Ok(InstalledMcpServer {
        manifest,
        registration,
    })
}

fn notify_directory(server_id: &str, generation: i64) {
    service_notify(ServiceNotification::tool_directory_changed(
        server_id, generation,
    ));
}
