use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Normalize a path-like value to a forward-slash string (POSIX-style).
pub trait AsPosixPath {
    fn as_posix_path(&self) -> String;
}

impl AsPosixPath for str {
    fn as_posix_path(&self) -> String {
        self.replace('\\', "/")
    }
}

impl AsPosixPath for String {
    fn as_posix_path(&self) -> String {
        self.as_str().as_posix_path()
    }
}

impl AsPosixPath for Path {
    fn as_posix_path(&self) -> String {
        self.to_string_lossy().replace('\\', "/")
    }
}

impl AsPosixPath for PathBuf {
    fn as_posix_path(&self) -> String {
        self.as_path().as_posix_path()
    }
}

pub fn resolve_cli_path(launch_dir: &Path, value: Option<&Path>) -> PathBuf {
    let path = value.unwrap_or_else(|| Path::new("."));
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        launch_dir.join(path)
    }
}

pub fn normalize_session_id(value: Option<&str>) -> Result<String> {
    let id = value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().simple().to_string());
    if id.contains('/') || id.contains('\\') || id.contains("..") {
        anyhow::bail!("--session must be a simple id, not a path");
    }
    Ok(id)
}

pub fn current_exe_dir() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("failed to resolve current executable path")?;
    #[cfg(target_os = "linux")]
    let (appimage, appdir) = (
        std::env::var_os("APPIMAGE").map(PathBuf::from),
        std::env::var_os("APPDIR").map(PathBuf::from),
    );
    #[cfg(not(target_os = "linux"))]
    let (appimage, appdir): (Option<PathBuf>, Option<PathBuf>) = (None, None);
    executable_directory(&exe, appimage.as_deref(), appdir.as_deref())
}

fn executable_directory(
    exe: &Path,
    appimage: Option<&Path>,
    appdir: Option<&Path>,
) -> Result<PathBuf> {
    // AppImage's current_exe points into a temporary, read-only mount. Portable
    // settings, data and ${exe_dir} runtimes belong beside the original image.
    // Check membership so child/native processes ignore inherited APPIMAGE vars.
    let exe = appimage
        .filter(|image| {
            image.is_absolute()
                && appdir.is_some_and(|dir| dir.is_absolute() && exe.starts_with(dir))
        })
        .unwrap_or(exe);
    exe.parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow::anyhow!("failed to resolve executable directory"))
}

pub async fn resolve_config_path(
    launch_dir: &Path,
    workspace: &Path,
    explicit_config: Option<&Path>,
) -> Result<PathBuf> {
    let user_config = default_user_config_path();
    let exe_dir = current_exe_dir()?;
    let exe_config = exe_dir.join("config.yaml");
    resolve_config_path_with_candidates(
        launch_dir,
        workspace,
        explicit_config,
        user_config.as_deref(),
        &exe_config,
    )
    .await
}

async fn resolve_config_path_with_candidates(
    launch_dir: &Path,
    workspace: &Path,
    explicit_config: Option<&Path>,
    user_config: Option<&Path>,
    exe_config: &Path,
) -> Result<PathBuf> {
    if let Some(config) = explicit_config {
        let path = if config.is_absolute() {
            config.to_path_buf()
        } else {
            launch_dir.join(config)
        };
        if !tokio::fs::try_exists(&path).await? {
            anyhow::bail!("config file not found at {}", path.display());
        }
        return Ok(path);
    }

    let workspace_config = workspace.join(".dolores").join("config.yaml");
    if tokio::fs::try_exists(&workspace_config).await? {
        return Ok(workspace_config);
    }

    if let Some(user_config) = user_config
        && tokio::fs::try_exists(user_config).await?
    {
        return Ok(user_config.to_path_buf());
    }

    if tokio::fs::try_exists(&exe_config).await? {
        return Ok(exe_config.to_path_buf());
    }

    let mut looked = vec![workspace_config.display().to_string()];
    if let Some(user_config) = user_config {
        looked.push(user_config.display().to_string());
    }
    looked.push(exe_config.display().to_string());
    anyhow::bail!("config.yaml not found. Looked for {}", looked.join(", "));
}

fn default_user_config_path() -> Option<PathBuf> {
    user_home_dir().map(|home| home.join(".dolores").join("config.yaml"))
}

fn user_home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .or_else(|| {
                let drive = std::env::var_os("HOMEDRIVE")?;
                let path = std::env::var_os("HOMEPATH")?;
                Some(PathBuf::from(format!(
                    "{}{}",
                    drive.to_string_lossy(),
                    path.to_string_lossy()
                )))
            })
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn appimage_data_uses_the_original_image_directory() {
        let appdir = Path::new("/tmp/.mount_Dolores ABC");
        let image = Path::new("/home/user/My Apps/Dolores.AppImage");
        assert_eq!(
            executable_directory(&appdir.join("usr/bin/dolores"), Some(image), Some(appdir))
                .unwrap(),
            image.parent().unwrap()
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn native_executable_ignores_missing_relative_or_inherited_appimage_paths() {
        let native = Path::new("/opt/dolores/dolores");
        let image = Path::new("/home/user/Dolores.AppImage");
        for (appimage, appdir) in [
            (None, None),
            (Some(image), None),
            (Some(image), Some(Path::new("/tmp/.mount_Dolores"))),
            (
                Some(Path::new("Dolores.AppImage")),
                Some(Path::new("/opt/dolores")),
            ),
            (Some(image), Some(Path::new("."))),
            (Some(image), Some(Path::new("/opt/dolor"))),
        ] {
            assert_eq!(
                executable_directory(native, appimage, appdir).unwrap(),
                native.parent().unwrap()
            );
        }
    }

    #[test]
    fn workspace_defaults_to_launch_dir_and_relative_paths_resolve_from_launch_dir() {
        let launch_dir = Path::new("D:/launch");
        assert_eq!(resolve_cli_path(launch_dir, None), launch_dir.join("."));
        assert_eq!(
            resolve_cli_path(launch_dir, Some(Path::new("project"))),
            launch_dir.join("project")
        );
    }

    #[tokio::test]
    async fn config_lookup_prefers_workspace_override() {
        let tmp = tempfile::tempdir().unwrap();
        let launch = tmp.path().join("launch");
        let workspace = tmp.path().join("workspace");
        let user_config = tmp.path().join("home/.dolores/config.yaml");
        let exe_config = tmp.path().join("exe/config.yaml");
        tokio::fs::create_dir_all(workspace.join(".dolores"))
            .await
            .unwrap();
        let workspace_config = workspace.join(".dolores/config.yaml");
        tokio::fs::write(&workspace_config, "").await.unwrap();
        tokio::fs::create_dir_all(user_config.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&user_config, "").await.unwrap();
        tokio::fs::create_dir_all(exe_config.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&exe_config, "").await.unwrap();
        let path = resolve_config_path_with_candidates(
            &launch,
            &workspace,
            None,
            Some(&user_config),
            &exe_config,
        )
        .await
        .unwrap();
        assert_eq!(path, workspace_config);
    }

    #[tokio::test]
    async fn config_lookup_uses_user_config_before_exe_config() {
        let tmp = tempfile::tempdir().unwrap();
        let launch = tmp.path().join("launch");
        let workspace = tmp.path().join("workspace");
        let user_config = tmp.path().join("home/.dolores/config.yaml");
        let exe_config = tmp.path().join("exe/config.yaml");
        tokio::fs::create_dir_all(user_config.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&user_config, "").await.unwrap();
        tokio::fs::create_dir_all(exe_config.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&exe_config, "").await.unwrap();

        let path = resolve_config_path_with_candidates(
            &launch,
            &workspace,
            None,
            Some(&user_config),
            &exe_config,
        )
        .await
        .unwrap();
        assert_eq!(path, user_config);
    }

    #[tokio::test]
    async fn config_lookup_falls_back_to_exe_config() {
        let tmp = tempfile::tempdir().unwrap();
        let launch = tmp.path().join("launch");
        let workspace = tmp.path().join("workspace");
        let user_config = tmp.path().join("home/.dolores/config.yaml");
        let exe_config = tmp.path().join("exe/config.yaml");
        tokio::fs::create_dir_all(exe_config.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&exe_config, "").await.unwrap();

        let path = resolve_config_path_with_candidates(
            &launch,
            &workspace,
            None,
            Some(&user_config),
            &exe_config,
        )
        .await
        .unwrap();
        assert_eq!(path, exe_config);
    }

    #[tokio::test]
    async fn explicit_config_is_resolved_from_launch_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let launch = tmp.path().join("launch");
        tokio::fs::create_dir_all(&launch).await.unwrap();
        tokio::fs::write(launch.join("custom.yaml"), "")
            .await
            .unwrap();
        let path = resolve_config_path(&launch, tmp.path(), Some(Path::new("custom.yaml")))
            .await
            .unwrap();
        assert_eq!(path, launch.join("custom.yaml"));
    }

    #[test]
    fn as_posix_path_replaces_backslashes() {
        assert_eq!(
            Path::new(r"D:\Workspace\Rust\project").as_posix_path(),
            "D:/Workspace/Rust/project"
        );
        assert_eq!(r"a\b\c".as_posix_path(), "a/b/c");
        assert_eq!(PathBuf::from(r"foo\bar").as_posix_path(), "foo/bar");
    }

    #[test]
    fn session_id_must_not_be_a_path() {
        assert!(normalize_session_id(Some("abc")).is_ok());
        assert!(normalize_session_id(Some("../abc")).is_err());
        assert!(normalize_session_id(Some("a/b")).is_err());
    }
}
