use super::{InstallationManager, InstallerPackage};
use anyhow::{Context, Result, ensure};
use std::borrow::Cow;

/// Trusted installer assets supplied by the embedding application, never by the HTTP API.
#[derive(Clone, Copy)]
pub struct BuiltinInstaller {
    pub id: &'static str,
    pub archive: &'static [u8],
}

impl InstallationManager {
    pub async fn register_builtins(&self, installers: &[BuiltinInstaller]) -> Result<()> {
        for installer in installers {
            self.register_builtin(installer.id, Cow::Borrowed(installer.archive))
                .await
                .with_context(|| format!("Register built-in installer {}", installer.id))?;
        }
        // The host's current declaration is authoritative. Withdraw retired
        // app-owned packages from the catalog, retaining resources and job files.
        let ids: Vec<_> = installers.iter().map(|installer| installer.id).collect();
        self.store().retain_builtins(&ids).await?;
        Ok(())
    }

    pub(super) async fn register_builtin(
        &self,
        id: &str,
        bytes: Cow<'static, [u8]>,
    ) -> Result<InstallerPackage> {
        ensure!(
            bytes.len() <= super::archive::MAX_ARCHIVE_BYTES,
            "Installer archive exceeds 128 MiB"
        );
        let (archive_digest, bytes) =
            tokio::task::spawn_blocking(move || (blake3::hash(&bytes).to_hex().to_string(), bytes))
                .await?;
        if let Some(package) = self.store().cached_builtin(id, &archive_digest).await? {
            // Jobs verify the full package before executing. Startup only needs the
            // catalog; avoid unpacking the bundled native executables on every launch.
            if self
                .store()
                .root
                .join("packages")
                .join(&package.digest)
                .is_dir()
            {
                return Ok(package);
            }
        }
        let package = self.import_bytes(bytes, Some(id)).await?;
        self.store()
            .cache_builtin(id, &archive_digest, &package.digest)
            .await?;
        Ok(package)
    }
}
