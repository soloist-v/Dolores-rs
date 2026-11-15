//! Local workspace launching belongs to the desktop shell.
use anyhow::{Context, bail};
use dolores_server::api::*;
use std::{
    path::{Path, PathBuf},
    process::Command,
};

pub async fn open_session_workspace(
    service: &dolores_server::application::CoreService,
    request: SessionActionRequest,
) -> Result<(), String> {
    let path = session_workspace_path(service, &request.session_id)
        .await
        .map_err(format_command_error)?;
    open_path_in_file_manager(&path).map_err(format_command_error)
}

pub async fn open_session_workspace_with(
    service: &dolores_server::application::CoreService,
    request: OpenSessionWorkspaceRequest,
) -> Result<(), String> {
    let path = session_workspace_path(service, &request.session_id)
        .await
        .map_err(format_command_error)?;
    let settings = load_desktop_settings()
        .await
        .map_err(format_command_error)?;
    let openers = effective_workspace_openers(&settings);
    let opener = openers
        .items
        .iter()
        .find(|item| item.enabled && item.id == request.opener_id)
        .ok_or_else(|| format!("Workspace opener is unavailable: {}", request.opener_id))?;
    open_path_with_workspace_opener(&path, opener).map_err(format_command_error)
}

pub fn open_path_in_file_manager(path: &Path) -> anyhow::Result<()> {
    let mut command = file_manager_command(path)?;
    command.spawn()?;
    Ok(())
}

pub fn open_path_with_workspace_opener(
    path: &Path,
    opener: &WorkspaceOpenerSettings,
) -> anyhow::Result<()> {
    match opener.kind.as_str() {
        "fileManager" => open_path_in_file_manager(path),
        "command" => {
            let executable = workspace_opener_executable(&opener.command)?;
            let workspace = path.to_string_lossy();
            let mut command = Command::new(&executable);
            command.args(
                opener
                    .args
                    .iter()
                    .map(|arg| arg.replace("{workspace}", workspace.as_ref())),
            );
            command.spawn().with_context(|| {
                format!(
                    "failed to launch workspace opener {} ({})",
                    opener.label,
                    executable.display()
                )
            })?;
            Ok(())
        }
        _ => bail!("Unsupported workspace opener kind: {}", opener.kind),
    }
}

fn workspace_opener_executable(value: &str) -> anyhow::Result<PathBuf> {
    let value = value.trim();
    if value.is_empty() {
        bail!("Workspace opener command is required");
    }
    if value.starts_with(EXE_DIR_VAR) {
        config_path_to_absolute(value)
    } else {
        Ok(PathBuf::from(value))
    }
}

fn file_manager_command(path: &Path) -> anyhow::Result<Command> {
    #[cfg(target_os = "windows")]
    {
        let mut command = Command::new("explorer.exe");
        command.arg(windows_explorer_path(path));
        return Ok(command);
    }

    #[cfg(target_os = "macos")]
    {
        let mut command = Command::new("open");
        command.arg(path);
        return Ok(command);
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut command = Command::new("xdg-open");
        command.arg(path);
        return Ok(command);
    }

    #[cfg(not(any(windows, target_os = "macos", unix)))]
    {
        let _ = path;
        anyhow::bail!("opening folders is not supported on this platform");
    }
}

#[cfg(target_os = "windows")]
fn windows_explorer_path(path: &Path) -> String {
    let mut value = path.to_string_lossy().replace('/', "\\");
    if let Some(stripped) = value.strip_prefix(r"\\?\") {
        value = stripped.to_string();
    }
    value
}
