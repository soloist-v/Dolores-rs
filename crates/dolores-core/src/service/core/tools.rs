use crate::database::model::{InstalledTool, Table, ToolManifest, ToolRegistration};
use crate::service::core::CoreService;
use crate::service::request::QueryTools;
use anyhow::{Context, anyhow, bail};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use uuid::Uuid;

const MAX_TOOL_PACKAGE_ENTRIES: usize = 100_000;
const MAX_TOOL_PACKAGE_UNCOMPRESSED_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_TOOL_ICON_BYTES: u64 = 2 * 1024 * 1024;

impl CoreService {
    pub async fn list_tools(&self, req: QueryTools) -> anyhow::Result<Vec<InstalledTool>> {
        let offset = req.effective_offset();
        let limit = req.effective_limit();
        let registrations =
            ToolRegistration::query(self.ctx.data_home().db_pool(), limit, offset).await?;
        let mut tools = Vec::with_capacity(registrations.len());
        for registration in registrations {
            tools.push(
                load_installed_tool(
                    self.ctx.data_home().root(),
                    self.ctx.data_home().tools_dir(),
                    registration,
                )
                .await?,
            );
        }
        Ok(tools)
    }

    /// Register an existing tool directory, or update only its local path and
    /// agent authorization. The manifest remains the source of tool behavior
    /// and is never rewritten by this operation.
    pub async fn upsert_tool_registration(
        &self,
        registration: ToolRegistration,
    ) -> anyhow::Result<InstalledTool> {
        let tool = load_installed_tool(
            self.ctx.data_home().root(),
            self.ctx.data_home().tools_dir(),
            registration,
        )
        .await?;
        tool.registration
            .upsert(self.ctx.data_home().db_pool())
            .await?;
        Ok(tool)
    }

    pub async fn install_tool(&self, pkg: PathBuf) -> anyhow::Result<InstalledTool> {
        validate_package_file(&pkg).await?;
        let tools_dir = self.ctx.data_home().tools_dir();
        let staging_dir = tools_dir.join(format!(".install-{}", Uuid::now_v7()));
        tokio::fs::create_dir(&staging_dir).await.with_context(|| {
            format!(
                "failed to create tool installation staging directory {}",
                staging_dir.display()
            )
        })?;

        if let Err(error) = extract_tool_package(pkg, staging_dir.clone()).await {
            let _ = tokio::fs::remove_dir_all(&staging_dir).await;
            return Err(error);
        }
        let manifest = match ToolManifest::load(&staging_dir).await {
            Ok(manifest) => manifest,
            Err(error) => {
                let _ = tokio::fs::remove_dir_all(&staging_dir).await;
                return Err(error).context("tool package must contain a valid root manifest.json");
            }
        };
        if let Err(error) = validate_tool_icon(&manifest, &staging_dir).await {
            let _ = tokio::fs::remove_dir_all(&staging_dir).await;
            return Err(error).context("tool package contains an invalid icon");
        }
        let registration = ToolRegistration::new_unpersisted(manifest.id.clone());
        let home_dir = registration.resolve_home_dir(self.ctx.data_home().root(), tools_dir)?;
        let home_dir = match prepare_install_destination(tools_dir, &home_dir).await {
            Ok(home_dir) => home_dir,
            Err(error) => {
                let _ = tokio::fs::remove_dir_all(&staging_dir).await;
                return Err(error);
            }
        };
        // Re-check immediately before the rename. Extraction runs on a
        // blocking worker and another request may have created the target or
        // replaced a parent with a symlink in the meantime.
        let home_dir = match prepare_install_destination(tools_dir, &home_dir).await {
            Ok(home_dir) => home_dir,
            Err(error) => {
                let _ = tokio::fs::remove_dir_all(&staging_dir).await;
                return Err(error);
            }
        };
        if let Err(error) = tokio::fs::rename(&staging_dir, &home_dir).await {
            let _ = tokio::fs::remove_dir_all(&staging_dir).await;
            return Err(error).with_context(|| {
                format!("failed to move installed tool into {}", home_dir.display())
            });
        }

        if let Err(error) = registration.insert(self.ctx.data_home().db_pool()).await {
            if let Err(rollback_error) = remove_tool_home_dir(tools_dir, &home_dir).await {
                return Err(error).context(format!(
                    "failed to persist tool {}; additionally failed to roll back {}: {rollback_error:#}",
                    registration.id,
                    home_dir.display()
                ));
            }
            return Err(error)
                .with_context(|| format!("failed to persist installed tool {}", registration.id));
        }
        Ok(InstalledTool {
            manifest,
            registration,
        })
    }

    pub async fn uninstall_tool(&self, tool_id: &str) -> anyhow::Result<()> {
        let tool = ToolRegistration::find_by_id(self.ctx.data_home().db_pool(), tool_id).await?;
        let tools_dir = self.ctx.data_home().tools_dir();
        let home_dir = tool.resolve_home_dir(self.ctx.data_home().root(), tools_dir)?;
        remove_tool_home_dir(tools_dir, &home_dir).await?;
        tool.delete(self.ctx.data_home().db_pool()).await?;
        Ok(())
    }
}

async fn load_installed_tool(
    data_home: &Path,
    tools_dir: &Path,
    registration: ToolRegistration,
) -> anyhow::Result<InstalledTool> {
    let home_dir = registration.resolve_home_dir(data_home, tools_dir)?;
    validate_existing_tool_home(tools_dir, &home_dir).await?;
    let manifest = ToolManifest::load(&home_dir).await?;
    if manifest.id != registration.id {
        bail!(
            "tool manifest id mismatch in {}: registration={:?}, manifest={:?}",
            home_dir.display(),
            registration.id,
            manifest.id
        );
    }
    Ok(InstalledTool {
        manifest,
        registration,
    })
}

async fn validate_tool_icon(manifest: &ToolManifest, home_dir: &Path) -> anyhow::Result<()> {
    let Some(icon_path) = manifest.resolve_icon_path(home_dir)? else {
        return Ok(());
    };
    let metadata = tokio::fs::symlink_metadata(&icon_path)
        .await
        .with_context(|| format!("failed to inspect tool icon {}", icon_path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!("tool icon is not a regular file: {}", icon_path.display());
    }
    let canonical_home = tokio::fs::canonicalize(home_dir)
        .await
        .with_context(|| format!("failed to resolve tool home {}", home_dir.display()))?;
    let canonical_icon = tokio::fs::canonicalize(&icon_path)
        .await
        .with_context(|| format!("failed to resolve tool icon {}", icon_path.display()))?;
    if !canonical_icon.starts_with(&canonical_home) {
        bail!(
            "tool icon is outside the tool home: {}",
            canonical_icon.display()
        );
    }
    if metadata.len() > MAX_TOOL_ICON_BYTES {
        bail!(
            "tool icon is too large: {} bytes (maximum {})",
            metadata.len(),
            MAX_TOOL_ICON_BYTES
        );
    }
    let supported = icon_path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp"
            )
        })
        .unwrap_or(false);
    if !supported {
        bail!(
            "unsupported tool icon format (expected png, jpg, jpeg, or webp): {}",
            icon_path.display()
        );
    }
    Ok(())
}

async fn validate_package_file(pkg: &Path) -> anyhow::Result<()> {
    let metadata = tokio::fs::symlink_metadata(pkg)
        .await
        .with_context(|| format!("failed to inspect tool package {}", pkg.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!("tool package must be a regular ZIP file: {}", pkg.display());
    }
    Ok(())
}

async fn prepare_install_destination(tools_dir: &Path, home_dir: &Path) -> anyhow::Result<PathBuf> {
    let lexical_root = normalize_lexically(tools_dir);
    let lexical_home = normalize_lexically(home_dir);
    if lexical_home == lexical_root || !lexical_home.starts_with(&lexical_root) {
        bail!(
            "refusing to install tool directory outside tools root: {}",
            home_dir.display()
        );
    }

    let root_metadata = tokio::fs::symlink_metadata(&lexical_root)
        .await
        .with_context(|| format!("failed to inspect tools root {}", lexical_root.display()))?;
    if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
        bail!(
            "tools root must be a real directory: {}",
            lexical_root.display()
        );
    }

    let relative = lexical_home
        .strip_prefix(&lexical_root)
        .expect("tool home was checked to be below tools root");
    let mut current = lexical_root;
    let component_count = relative.components().count();
    for (index, component) in relative.components().enumerate() {
        let Component::Normal(component) = component else {
            bail!("invalid tool home directory: {}", lexical_home.display());
        };
        current.push(component);
        if index + 1 == component_count {
            break;
        }

        match tokio::fs::symlink_metadata(&current).await {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                bail!(
                    "refusing to install through a symlinked directory: {}",
                    current.display()
                );
            }
            Ok(metadata) if !metadata.is_dir() => {
                bail!("tool home parent is not a directory: {}", current.display());
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                tokio::fs::create_dir(&current).await.with_context(|| {
                    format!("failed to create tool home parent {}", current.display())
                })?;
            }
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("failed to inspect tool home parent {}", current.display())
                });
            }
        }
    }

    match tokio::fs::symlink_metadata(&lexical_home).await {
        Ok(_) => bail!(
            "refusing to overwrite existing tool home: {}",
            lexical_home.display()
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(lexical_home),
        Err(error) => Err(error)
            .with_context(|| format!("failed to inspect tool home {}", lexical_home.display())),
    }
}

async fn validate_existing_tool_home(tools_dir: &Path, home_dir: &Path) -> anyhow::Result<PathBuf> {
    let lexical_root = normalize_lexically(tools_dir);
    let lexical_home = normalize_lexically(home_dir);
    if lexical_home == lexical_root || !lexical_home.starts_with(&lexical_root) {
        bail!(
            "tool directory is outside tools root: {}",
            home_dir.display()
        );
    }
    let root_metadata = tokio::fs::symlink_metadata(&lexical_root)
        .await
        .with_context(|| format!("failed to inspect tools root {}", lexical_root.display()))?;
    if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
        bail!(
            "tools root must be a real directory: {}",
            lexical_root.display()
        );
    }
    let metadata = tokio::fs::symlink_metadata(&lexical_home)
        .await
        .with_context(|| format!("failed to inspect tool home {}", lexical_home.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        bail!(
            "tool home is not a real directory: {}",
            lexical_home.display()
        );
    }
    let canonical_root = tokio::fs::canonicalize(&lexical_root)
        .await
        .with_context(|| format!("failed to resolve tools root {}", lexical_root.display()))?;
    let canonical_home = tokio::fs::canonicalize(&lexical_home)
        .await
        .with_context(|| format!("failed to resolve tool home {}", lexical_home.display()))?;
    if canonical_home == canonical_root || !canonical_home.starts_with(&canonical_root) {
        bail!(
            "tool directory is outside tools root: {}",
            canonical_home.display()
        );
    }
    Ok(lexical_home)
}

async fn extract_tool_package(pkg: PathBuf, destination: PathBuf) -> anyhow::Result<()> {
    tokio::task::spawn_blocking(move || extract_tool_package_blocking(&pkg, &destination))
        .await
        .context("tool package extraction task failed")?
}

fn extract_tool_package_blocking(pkg: &Path, destination: &Path) -> anyhow::Result<()> {
    let archive_file = File::open(pkg)
        .with_context(|| format!("failed to open tool package {}", pkg.display()))?;
    let mut archive = zip::ZipArchive::new(archive_file)
        .with_context(|| format!("invalid ZIP tool package {}", pkg.display()))?;

    if archive.len() > MAX_TOOL_PACKAGE_ENTRIES {
        bail!(
            "tool package contains too many entries: {} (maximum {})",
            archive.len(),
            MAX_TOOL_PACKAGE_ENTRIES
        );
    }

    let mut total_size = 0_u64;
    for index in 0..archive.len() {
        let entry = archive.by_index(index)?;
        validate_archive_entry(&entry, index)?;
        total_size = total_size
            .checked_add(entry.size())
            .ok_or_else(|| anyhow!("tool package uncompressed size overflow"))?;
        if total_size > MAX_TOOL_PACKAGE_UNCOMPRESSED_BYTES {
            bail!(
                "tool package is too large after extraction (maximum {} bytes)",
                MAX_TOOL_PACKAGE_UNCOMPRESSED_BYTES
            );
        }
    }

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let relative_path = entry
            .enclosed_name()
            .ok_or_else(|| anyhow!("unsafe ZIP entry path at index {index}: {}", entry.name()))?
            .to_owned();
        let output_path = destination.join(relative_path);

        if entry.is_dir() {
            std::fs::create_dir_all(&output_path).with_context(|| {
                format!(
                    "failed to create package directory {}",
                    output_path.display()
                )
            })?;
            continue;
        }

        let parent = output_path
            .parent()
            .ok_or_else(|| anyhow!("ZIP entry has no parent: {}", output_path.display()))?;
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create package directory {}", parent.display()))?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&output_path)
            .with_context(|| {
                format!(
                    "failed to create package file {}; duplicate entries are not allowed",
                    output_path.display()
                )
            })?;
        let expected_size = entry.size();
        let extracted_size = std::io::copy(&mut entry, &mut output)
            .with_context(|| format!("failed to extract {}", output_path.display()))?;
        if extracted_size != expected_size {
            bail!(
                "ZIP entry size mismatch for {}: expected {} bytes, extracted {}",
                output_path.display(),
                expected_size,
                extracted_size
            );
        }
        output
            .flush()
            .with_context(|| format!("failed to flush {}", output_path.display()))?;

        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&output_path, std::fs::Permissions::from_mode(mode & 0o777))
                .with_context(|| {
                    format!("failed to set permissions on {}", output_path.display())
                })?;
        }
    }
    Ok(())
}

fn validate_archive_entry<R: Read>(
    entry: &zip::read::ZipFile<'_, R>,
    index: usize,
) -> anyhow::Result<()> {
    let enclosed = entry
        .enclosed_name()
        .ok_or_else(|| anyhow!("unsafe ZIP entry path at index {index}: {}", entry.name()))?;
    if enclosed.as_os_str().is_empty() {
        bail!("ZIP entry at index {index} has an empty path");
    }
    if let Some(mode) = entry.unix_mode() {
        let file_type = mode & 0o170000;
        if file_type != 0 && file_type != 0o040000 && file_type != 0o100000 {
            bail!(
                "ZIP entry at index {index} is not a regular file or directory: {}",
                entry.name()
            );
        }
    }
    Ok(())
}

async fn remove_tool_home_dir(tools_dir: &Path, home_dir: &Path) -> anyhow::Result<()> {
    let lexical_root = normalize_lexically(tools_dir);
    let lexical_home = normalize_lexically(home_dir);
    if lexical_home == lexical_root || !lexical_home.starts_with(&lexical_root) {
        bail!(
            "refusing to uninstall tool directory outside tools root: {}",
            home_dir.display()
        );
    }

    let metadata = match tokio::fs::symlink_metadata(&lexical_home).await {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error).with_context(|| {
                format!(
                    "failed to inspect tool directory {}",
                    lexical_home.display()
                )
            });
        }
    };
    if metadata.file_type().is_symlink() {
        bail!(
            "refusing to uninstall a symlinked tool directory: {}",
            lexical_home.display()
        );
    }
    if !metadata.is_dir() {
        bail!("tool home is not a directory: {}", lexical_home.display());
    }

    let canonical_root = tokio::fs::canonicalize(&lexical_root)
        .await
        .with_context(|| format!("failed to resolve tools root {}", lexical_root.display()))?;
    let canonical_home = tokio::fs::canonicalize(&lexical_home)
        .await
        .with_context(|| {
            format!(
                "failed to resolve tool directory {}",
                lexical_home.display()
            )
        })?;
    if canonical_home == canonical_root || !canonical_home.starts_with(&canonical_root) {
        bail!(
            "refusing to uninstall tool directory outside tools root: {}",
            canonical_home.display()
        );
    }

    tokio::fs::remove_dir_all(&lexical_home)
        .await
        .with_context(|| format!("failed to remove tool directory {}", lexical_home.display()))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::model::{
        AgentKind, CommandToolCfg, InstalledTool, OutputAdapterCfg, TOOL_MANIFEST_FILE,
        ToolManifest, ToolRegistration, ToolSpecCfg,
    };
    use serde_json::json;
    use std::collections::BTreeSet;
    use zip::write::SimpleFileOptions;

    fn tool(id: &str) -> InstalledTool {
        InstalledTool {
            manifest: ToolManifest::new(
                id.to_string(),
                format!("tool-{id}"),
                format!("test tool {id}"),
                vec!["test".into()],
                ToolSpecCfg::Command(CommandToolCfg::new_unpersisted(
                    true,
                    1_000,
                    "test-program".to_string(),
                    Vec::new(),
                    None,
                    json!({"type": "object"}),
                    OutputAdapterCfg::Raw,
                )),
            ),
            registration: ToolRegistration {
                id: id.to_string(),
                home_dir: format!("${{tools_dir}}/{id}"),
                allowed_agent_kinds: BTreeSet::from([AgentKind::Main]),
            },
        }
    }

    fn write_zip(path: &Path, manifest: Option<&ToolManifest>, entries: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let mut archive = zip::ZipWriter::new(file);
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        if let Some(manifest) = manifest {
            archive.start_file(TOOL_MANIFEST_FILE, options).unwrap();
            archive
                .write_all(&serde_json::to_vec(manifest).unwrap())
                .unwrap();
        }
        for (name, contents) in entries {
            archive.start_file(*name, options).unwrap();
            archive.write_all(contents).unwrap();
        }
        archive.finish().unwrap();
    }

    #[tokio::test]
    async fn install_tool_extracts_zip_and_persists_config() {
        let temp = tempfile::tempdir().unwrap();
        let data_home = temp.path().join("data");
        let package = temp.path().join("tool.zip");
        let manifest = tool("installed").manifest;
        write_zip(
            &package,
            Some(&manifest),
            &[("bin/tool.cmd", b"echo installed"), ("README.md", b"hello")],
        );
        let service = CoreService::new(&data_home).await.unwrap();

        service.install_tool(package.clone()).await.unwrap();

        let home = data_home.join("tools/installed");
        assert_eq!(
            tokio::fs::read_to_string(home.join("bin/tool.cmd"))
                .await
                .unwrap(),
            "echo installed"
        );
        assert_eq!(
            tokio::fs::read_to_string(home.join("README.md"))
                .await
                .unwrap(),
            "hello"
        );
        assert!(package.is_file());
        let configs = service.list_tools(QueryTools::default()).await.unwrap();
        assert_eq!(configs.len(), 1);
        assert_eq!(configs[0].registration.id, "installed");
    }

    #[tokio::test]
    async fn install_tool_keeps_manifest_icon_in_home_directory() {
        let temp = tempfile::tempdir().unwrap();
        let data_home = temp.path().join("data");
        let package = temp.path().join("tool-with-icon.zip");
        let mut manifest = tool("with-icon").manifest;
        manifest.icon = Some("assets/icon.png".into());
        write_zip(&package, Some(&manifest), &[("assets/icon.png", b"png")]);
        let service = CoreService::new(&data_home).await.unwrap();

        let installed = service.install_tool(package).await.unwrap();

        assert_eq!(installed.manifest.icon.as_deref(), Some("assets/icon.png"));
        assert_eq!(
            tokio::fs::read(data_home.join("tools/with-icon/assets/icon.png"))
                .await
                .unwrap(),
            b"png"
        );
    }

    #[tokio::test]
    async fn install_tool_rejects_missing_manifest_icon() {
        let temp = tempfile::tempdir().unwrap();
        let data_home = temp.path().join("data");
        let package = temp.path().join("tool-without-icon.zip");
        let mut manifest = tool("without-icon").manifest;
        manifest.icon = Some("icon.png".into());
        write_zip(&package, Some(&manifest), &[]);
        let service = CoreService::new(&data_home).await.unwrap();

        let error = service.install_tool(package).await.unwrap_err();

        assert!(format!("{error:#}").contains("invalid icon"));
        assert!(!data_home.join("tools/without-icon").exists());
    }

    #[tokio::test]
    async fn install_tool_rejects_path_traversal_and_cleans_staging_dir() {
        let temp = tempfile::tempdir().unwrap();
        let data_home = temp.path().join("data");
        let package = temp.path().join("unsafe.zip");
        write_zip(
            &package,
            Some(&tool("unsafe").manifest),
            &[("../escaped.txt", b"escaped")],
        );
        let service = CoreService::new(&data_home).await.unwrap();

        let error = service.install_tool(package).await.unwrap_err();

        assert!(format!("{error:#}").contains("unsafe ZIP entry path"));
        assert!(!data_home.join("tools/unsafe").exists());
        assert!(!data_home.join("escaped.txt").exists());
        assert!(
            std::fs::read_dir(data_home.join("tools"))
                .unwrap()
                .all(|entry| !entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".install-"))
        );
        assert!(
            service
                .list_tools(QueryTools::default())
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn install_tool_requires_root_manifest() {
        let temp = tempfile::tempdir().unwrap();
        let data_home = temp.path().join("data");
        let package = temp.path().join("missing-manifest.zip");
        write_zip(&package, None, &[("payload.txt", b"payload")]);
        let service = CoreService::new(&data_home).await.unwrap();

        let error = service.install_tool(package).await.unwrap_err();

        assert!(format!("{error:#}").contains("valid root manifest.json"));
        assert!(
            ToolRegistration::all(service.ctx.data_home().db_pool())
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn existing_manifest_directory_can_be_registered_without_rewriting_it() {
        let temp = tempfile::tempdir().unwrap();
        let data_home = temp.path().join("data");
        let service = CoreService::new(&data_home).await.unwrap();
        let home = data_home.join("tools/local-tool");
        tokio::fs::create_dir(&home).await.unwrap();
        let manifest = tool("local-tool").manifest;
        manifest.write(&home).await.unwrap();
        let original_manifest = tokio::fs::read(home.join(TOOL_MANIFEST_FILE))
            .await
            .unwrap();
        let registration = ToolRegistration {
            id: "local-tool".into(),
            home_dir: "${tools_dir}/local-tool".into(),
            allowed_agent_kinds: BTreeSet::from([AgentKind::Recovery]),
        };

        let installed = service
            .upsert_tool_registration(registration)
            .await
            .unwrap();

        assert_eq!(installed.manifest, manifest);
        assert_eq!(
            installed.registration.allowed_agent_kinds,
            BTreeSet::from([AgentKind::Recovery])
        );
        assert_eq!(
            tokio::fs::read(home.join(TOOL_MANIFEST_FILE))
                .await
                .unwrap(),
            original_manifest
        );
    }

    #[tokio::test]
    async fn install_tool_does_not_replace_config_and_rolls_back_home() {
        let temp = tempfile::tempdir().unwrap();
        let data_home = temp.path().join("data");
        let package = temp.path().join("duplicate.zip");
        write_zip(
            &package,
            Some(&tool("duplicate").manifest),
            &[("payload.txt", b"payload")],
        );
        let service = CoreService::new(&data_home).await.unwrap();
        let registration = ToolRegistration::new_unpersisted("duplicate".into());
        registration
            .upsert(service.ctx.data_home().db_pool())
            .await
            .unwrap();

        let error = service.install_tool(package).await.unwrap_err();

        assert!(format!("{error:#}").contains("failed to persist installed tool duplicate"));
        assert!(!data_home.join("tools/duplicate").exists());
        assert_eq!(
            ToolRegistration::all(service.ctx.data_home().db_pool())
                .await
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn install_tool_does_not_overwrite_existing_home() {
        let temp = tempfile::tempdir().unwrap();
        let data_home = temp.path().join("data");
        let package = temp.path().join("existing.zip");
        write_zip(
            &package,
            Some(&tool("existing").manifest),
            &[("payload.txt", b"new")],
        );
        let service = CoreService::new(&data_home).await.unwrap();
        let home = data_home.join("tools/existing");
        tokio::fs::create_dir(&home).await.unwrap();
        tokio::fs::write(home.join("payload.txt"), "original")
            .await
            .unwrap();

        let error = service.install_tool(package).await.unwrap_err();

        assert!(format!("{error:#}").contains("refusing to overwrite existing tool home"));
        assert_eq!(
            tokio::fs::read_to_string(home.join("payload.txt"))
                .await
                .unwrap(),
            "original"
        );
        assert!(
            service
                .list_tools(QueryTools::default())
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn tool_config_crud_and_pagination() {
        let temp = tempfile::tempdir().unwrap();
        let service = CoreService::new(temp.path()).await.unwrap();
        for id in ["a", "b", "c"] {
            let installed = tool(id);
            let home = temp.path().join("tools").join(id);
            tokio::fs::create_dir(&home).await.unwrap();
            installed.manifest.write(&home).await.unwrap();
            service
                .upsert_tool_registration(installed.registration)
                .await
                .unwrap();
        }
        let installed_home = temp.path().join("tools").join("b");
        tokio::fs::create_dir_all(&installed_home).await.unwrap();
        tokio::fs::write(installed_home.join("payload.txt"), "payload")
            .await
            .unwrap();

        let page = service
            .list_tools(QueryTools {
                limit: Some(1),
                offset: Some(1),
            })
            .await
            .unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].registration.id, "b");

        service.uninstall_tool("b").await.unwrap();
        assert!(!installed_home.exists());
        let remaining = service.list_tools(QueryTools::default()).await.unwrap();
        assert_eq!(
            remaining
                .into_iter()
                .map(|tool| tool.registration.id)
                .collect::<Vec<_>>(),
            vec!["a", "c"]
        );
    }

    #[tokio::test]
    async fn uninstall_rejects_home_outside_tools_root() {
        let temp = tempfile::tempdir().unwrap();
        let service = CoreService::new(temp.path().join("data")).await.unwrap();
        let outside = temp.path().join("outside-tool");
        tokio::fs::create_dir_all(&outside).await.unwrap();
        let config = ToolRegistration {
            id: "outside".into(),
            home_dir: outside.to_string_lossy().into_owned(),
            allowed_agent_kinds: BTreeSet::from([AgentKind::Main]),
        };
        config
            .upsert(service.ctx.data_home().db_pool())
            .await
            .unwrap();

        let error = service.uninstall_tool("outside").await.unwrap_err();
        assert!(format!("{error:#}").contains("outside tools root"));
        assert!(outside.is_dir());
        assert_eq!(
            ToolRegistration::all(service.ctx.data_home().db_pool())
                .await
                .unwrap()
                .len(),
            1
        );
    }
}
