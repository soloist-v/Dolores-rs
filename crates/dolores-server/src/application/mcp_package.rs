use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use crate::application::CoreService;
use anyhow::{Context, bail};
use dolores_infra::config::ConfigTemplateContext;
use dolores_infra::database::model::{
    AgentKind, InstalledMcpServer, McpServerCredential, McpServerManifest, McpServerRegistration,
    Table,
};
use dolores_infra::domain::request::QueryMcpServers;
use dolores_infra::tools::discovery::{GlobalToolCatalogStore, catalog_tools_from_discovered};
use dolores_infra::tools::mcp::McpManager;
use dolores_infra::utils::paths::current_exe_dir;
use uuid::Uuid;

const MAX_PACKAGE_ENTRIES: usize = 100_000;
const MAX_PACKAGE_UNCOMPRESSED_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_ICON_BYTES: u64 = 2 * 1024 * 1024;

impl CoreService {
    pub async fn list_mcp_servers_page(
        &self,
        request: QueryMcpServers,
    ) -> anyhow::Result<Vec<InstalledMcpServer>> {
        let registrations = McpServerRegistration::query(
            self.ctx.data_home().db_pool(),
            request.effective_limit(),
            request.effective_offset(),
        )
        .await?;
        let mut servers = Vec::with_capacity(registrations.len());
        for registration in registrations {
            servers.push(self.load_installed_mcp_server(registration).await?);
        }
        Ok(servers)
    }

    pub async fn list_mcp_servers(&self) -> anyhow::Result<Vec<InstalledMcpServer>> {
        self.list_mcp_servers_page(QueryMcpServers::default()).await
    }

    pub async fn save_mcp_server(
        &self,
        manifest: McpServerManifest,
        mut registration: McpServerRegistration,
        credential: Option<McpServerCredential>,
    ) -> anyhow::Result<InstalledMcpServer> {
        manifest.validate()?;
        if manifest.id != registration.id {
            bail!(
                "MCP manifest id mismatch: registration={:?}, manifest={:?}",
                registration.id,
                manifest.id
            );
        }
        let default_home = format!("${{mcp_servers_dir}}/{}", registration.id);
        if registration.home_dir.trim().is_empty() || registration.home_dir == default_home {
            registration.home_dir = sqlx::query_scalar("SELECT home_dir FROM mcp_servers WHERE id=?")
                .bind(&registration.id).fetch_optional(self.ctx.data_home().db_pool()).await?.unwrap_or(default_home);
        }
        let (_, catalog_tools) = self
            .discover_mcp_server_definition(
                manifest.clone(),
                registration.clone(),
                credential.clone(),
            )
            .await?;
        let keeps_credential = matches!(
            &manifest.server,
            dolores_infra::database::model::McpServerSpec::StreamableHttp(config)
                | dolores_infra::database::model::McpServerSpec::Sse(config)
                if config.credential.is_some()
        );
        let home = registration.resolve_home_dir(
            self.ctx.data_home().root(),
            self.ctx.data_home().mcp_servers_dir(),
        )?;
        prepare_managed_home(self.ctx.data_home().mcp_servers_dir(), &home).await?;
        manifest.write(&home).await?;
        validate_icon(&manifest, &home).await?;
        registration.upsert(self.ctx.data_home().db_pool()).await?;
        if let Some(credential) = credential {
            credential.upsert(self.ctx.data_home().db_pool()).await?;
        } else if !keeps_credential {
            McpServerCredential::delete(self.ctx.data_home().db_pool(), &registration.id).await?;
        }
        let installed = InstalledMcpServer {
            manifest,
            registration,
        };
        let catalog = GlobalToolCatalogStore::new(self.ctx.data_home().db_pool().clone());
        let catalog_generation = catalog
            .replace_server_tools(&installed, &catalog_tools)
            .await?;
        if let Some(generation) = catalog_generation {
            dolores_infra::events::notify::service_notify(
                dolores_infra::events::notify::ServiceNotification::tool_directory_changed(
                    &installed.registration.id,
                    generation,
                ),
            );
        }
        Ok(installed)
    }

    pub async fn install_mcp_server(&self, package: PathBuf) -> anyhow::Result<InstalledMcpServer> {
        let metadata = tokio::fs::symlink_metadata(&package)
            .await
            .with_context(|| format!("failed to inspect MCP package {}", package.display()))?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            bail!(
                "MCP package must be a regular ZIP file: {}",
                package.display()
            );
        }

        let root = self.ctx.data_home().mcp_servers_dir();
        let staging = root.join(format!(".install-{}", Uuid::now_v7()));
        tokio::fs::create_dir(&staging).await?;
        if let Err(error) = extract_package(package, staging.clone()).await {
            let _ = tokio::fs::remove_dir_all(&staging).await;
            return Err(error);
        }
        let manifest = match McpServerManifest::load(&staging).await {
            Ok(manifest) => manifest,
            Err(error) => {
                let _ = tokio::fs::remove_dir_all(&staging).await;
                return Err(error).context("MCP package requires a valid root manifest.json");
            }
        };
        if let Err(error) = validate_icon(&manifest, &staging).await {
            let _ = tokio::fs::remove_dir_all(&staging).await;
            return Err(error);
        }
        let registration = McpServerRegistration::new_unpersisted(manifest.id.clone());
        let mut validation_registration = registration.clone();
        validation_registration.home_dir = staging.to_string_lossy().to_string();
        let context = ConfigTemplateContext {
            runtime_dir: self.ctx.runtimes().root,
            exe_dir: current_exe_dir().unwrap_or_default(),
            data_home: self.ctx.data_home().root().to_path_buf(),
            mcp_servers_dir: self.ctx.data_home().mcp_servers_dir().to_path_buf(),
            session_dir: self.ctx.data_home().test_dir().session().to_path_buf(),
            workspace: self.ctx.data_home().test_dir().workspace().to_path_buf(),
        };
        let discovery = McpManager::new(
            vec![InstalledMcpServer {
                manifest: manifest.clone(),
                registration: validation_registration.clone(),
            }],
            context,
            self.ctx.data_home().db_pool().clone(),
        )?
        .with_probe_scope(self.probe_scope.clone())
        .discover_server("install", AgentKind::Main, &validation_registration.id)
        .await;
        let discovered = match discovery {
            Ok(discovered) => discovered,
            Err(error) => {
                let _ = tokio::fs::remove_dir_all(&staging).await;
                return Err(error);
            }
        };
        let catalog_tools = catalog_tools_from_discovered(&discovered);
        drop(discovered);
        let home = registration.resolve_home_dir(self.ctx.data_home().root(), root)?;
        ensure_new_destination(root, &home).await?;
        if let Err(error) = tokio::fs::rename(&staging, &home).await {
            let _ = tokio::fs::remove_dir_all(&staging).await;
            return Err(error)
                .with_context(|| format!("failed to install MCP server into {}", home.display()));
        }
        if let Err(error) = registration.insert(self.ctx.data_home().db_pool()).await {
            let _ = remove_managed_home(root, &home).await;
            return Err(error).context("failed to persist MCP server registration");
        }
        let installed = InstalledMcpServer {
            manifest,
            registration,
        };
        let catalog = GlobalToolCatalogStore::new(self.ctx.data_home().db_pool().clone());
        let catalog_generation = catalog
            .replace_server_tools(&installed, &catalog_tools)
            .await?;
        if let Some(generation) = catalog_generation {
            dolores_infra::events::notify::service_notify(
                dolores_infra::events::notify::ServiceNotification::tool_directory_changed(
                    &installed.registration.id,
                    generation,
                ),
            );
        }
        Ok(installed)
    }

    pub async fn set_mcp_server_enabled(
        &self,
        server_id: &str,
        enabled: bool,
    ) -> anyhow::Result<()> {
        let mut registration =
            McpServerRegistration::find_by_id(self.ctx.data_home().db_pool(), server_id).await?;
        registration.enabled = enabled;
        registration.upsert(self.ctx.data_home().db_pool()).await?;
        let installed = self.load_installed_mcp_server(registration).await?;
        let catalog = GlobalToolCatalogStore::new(self.ctx.data_home().db_pool().clone());
        if let Some(generation) = catalog.sync_server(&installed).await? {
            dolores_infra::events::notify::service_notify(
                dolores_infra::events::notify::ServiceNotification::tool_directory_changed(
                    server_id, generation,
                ),
            );
        }
        Ok(())
    }

    pub async fn delete_mcp_server(&self, server_id: &str) -> anyhow::Result<()> {
        let registration =
            McpServerRegistration::find_by_id(self.ctx.data_home().db_pool(), server_id).await?;
        let home = registration.resolve_home_dir(
            self.ctx.data_home().root(),
            self.ctx.data_home().mcp_servers_dir(),
        )?;
        remove_managed_home(self.ctx.data_home().mcp_servers_dir(), &home).await?;
        registration.delete(self.ctx.data_home().db_pool()).await?;
        McpServerCredential::delete(self.ctx.data_home().db_pool(), server_id).await?;
        let catalog = GlobalToolCatalogStore::new(self.ctx.data_home().db_pool().clone());
        catalog.delete_server(server_id).await?;
        dolores_infra::events::notify::service_notify(
            dolores_infra::events::notify::ServiceNotification::tool_directory_changed(
                server_id,
                catalog.generation().await?,
            ),
        );
        Ok(())
    }

    async fn load_installed_mcp_server(
        &self,
        registration: McpServerRegistration,
    ) -> anyhow::Result<InstalledMcpServer> {
        let home = registration.resolve_home_dir(
            self.ctx.data_home().root(),
            self.ctx.data_home().mcp_servers_dir(),
        )?;
        validate_existing_home(self.ctx.data_home().mcp_servers_dir(), &home).await?;
        let manifest = McpServerManifest::load(&home).await?;
        if manifest.id != registration.id {
            bail!(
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
}

async fn prepare_managed_home(root: &Path, home: &Path) -> anyhow::Result<()> {
    let root = normalize_lexically(root);
    let home = normalize_lexically(home);
    ensure_below_root(&root, &home)?;
    let root_meta = tokio::fs::symlink_metadata(&root).await?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        bail!(
            "MCP servers root must be a real directory: {}",
            root.display()
        );
    }
    match tokio::fs::symlink_metadata(&home).await {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            bail!(
                "MCP server home must be a real directory: {}",
                home.display()
            )
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            tokio::fs::create_dir(&home).await?;
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

async fn ensure_new_destination(root: &Path, home: &Path) -> anyhow::Result<()> {
    let root = normalize_lexically(root);
    let home = normalize_lexically(home);
    ensure_below_root(&root, &home)?;
    match tokio::fs::symlink_metadata(&home).await {
        Ok(_) => bail!("refusing to overwrite MCP server home: {}", home.display()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

async fn validate_existing_home(root: &Path, home: &Path) -> anyhow::Result<()> {
    ensure_below_root(root, home)?;
    let metadata = tokio::fs::symlink_metadata(home).await?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        bail!(
            "MCP server home must be a real directory: {}",
            home.display()
        );
    }
    let canonical_root = tokio::fs::canonicalize(root).await?;
    let canonical_home = tokio::fs::canonicalize(home).await?;
    ensure_below_root(&canonical_root, &canonical_home)
}

async fn validate_icon(manifest: &McpServerManifest, home: &Path) -> anyhow::Result<()> {
    let Some(path) = manifest.resolve_icon_path(home)? else {
        return Ok(());
    };
    let metadata = tokio::fs::symlink_metadata(&path).await?;
    if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.len() > MAX_ICON_BYTES {
        bail!("invalid MCP server icon: {}", path.display());
    }
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !matches!(extension.as_str(), "png" | "jpg" | "jpeg" | "webp") {
        bail!("unsupported MCP server icon format: {}", path.display());
    }
    let canonical_home = tokio::fs::canonicalize(home).await?;
    let canonical_icon = tokio::fs::canonicalize(path).await?;
    if !canonical_icon.starts_with(canonical_home) {
        bail!("MCP server icon escapes its package home");
    }
    Ok(())
}

async fn remove_managed_home(root: &Path, home: &Path) -> anyhow::Result<()> {
    ensure_below_root(root, home)?;
    match tokio::fs::symlink_metadata(home).await {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            bail!(
                "refusing to remove invalid MCP server home: {}",
                home.display()
            )
        }
        Ok(_) => tokio::fs::remove_dir_all(home).await?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

fn ensure_below_root(root: &Path, home: &Path) -> anyhow::Result<()> {
    let root = normalize_lexically(root);
    let home = normalize_lexically(home);
    if home == root || !home.starts_with(&root) {
        bail!(
            "MCP server home is outside managed root: {}",
            home.display()
        );
    }
    Ok(())
}

fn normalize_lexically(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    normalized.push(Component::ParentDir.as_os_str());
                }
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

async fn extract_package(package: PathBuf, destination: PathBuf) -> anyhow::Result<()> {
    tokio::task::spawn_blocking(move || extract_package_blocking(&package, &destination))
        .await
        .context("MCP package extraction task failed")?
}

fn extract_package_blocking(package: &Path, destination: &Path) -> anyhow::Result<()> {
    let file = File::open(package)?;
    let mut archive = zip::ZipArchive::new(file)?;
    if archive.len() > MAX_PACKAGE_ENTRIES {
        bail!("MCP package contains too many entries");
    }
    let mut total = 0_u64;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let relative = entry
            .enclosed_name()
            .ok_or_else(|| anyhow::anyhow!("unsafe MCP package path: {}", entry.name()))?;
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            bail!("MCP packages may not contain symlinks");
        }
        total = total.saturating_add(entry.size());
        if total > MAX_PACKAGE_UNCOMPRESSED_BYTES {
            bail!("MCP package exceeds the uncompressed size limit");
        }
        let target = destination.join(relative);
        if entry.is_dir() {
            std::fs::create_dir_all(&target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)?;
        let mut remaining = entry.size();
        let mut buffer = [0_u8; 64 * 1024];
        while remaining > 0 {
            let read = entry.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            output.write_all(&buffer[..read])?;
            remaining = remaining.saturating_sub(read as u64);
        }
    }
    Ok(())
}
