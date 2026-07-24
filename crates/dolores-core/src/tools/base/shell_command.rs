use crate::tools::core::error::ToolError;
use crate::tools::core::handler::{ToolHandler, ToolSchema};
use crate::tools::core::normalize_windows_verbatim_path;
use crate::tools::{ToolHandlerOutput, ToolInvocationContext};
use anyhow::{Context, Result, anyhow, bail};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::time::timeout;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const NAME: &'static str = "shell_command";
pub fn make(root: impl AsRef<Path>) -> Box<dyn ToolHandler> {
    Box::new(ShellCommand {
        root: root.as_ref().to_path_buf(),
    })
}

pub struct ShellCommand {
    root: PathBuf,
}

#[async_trait]
impl ToolHandler for ShellCommand {
    fn name(&self) -> &str {
        NAME
    }

    fn aliases(&self) -> &'static [&'static str] {
        &[]
    }

    fn toolset(&self) -> &'static str {
        "base"
    }

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: NAME.to_string(),
            description: shell_command_description().to_string(),
            parameters: json!({
                "command": "string -- shell command",
                "cwd": "string optional -- working directory; relative paths resolve from the workspace and absolute paths are allowed",
                "timeout": "integer optional -- milliseconds, max 120000"
            }),
            strict: None,
        }
    }

    async fn execute(
        &self,
        args: Value,
        _ctx: &ToolInvocationContext,
    ) -> std::result::Result<ToolHandlerOutput, ToolError> {
        Ok(ToolHandlerOutput::Json(
            command_impl(self.root.clone(), args).await?,
        ))
    }

    fn emoji(&self) -> &'static str {
        "💻"
    }
}

async fn command_impl(root: PathBuf, args: Value) -> Result<Value> {
    let command = args
        .get("command")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("command is required"))?;
    let timeout_ms = args
        .get("timeout")
        .and_then(Value::as_u64)
        .unwrap_or(30_000)
        .min(120_000);
    let cwd = resolve_command_cwd(&root, args.get("cwd")).await?;
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("powershell.exe");
        c.arg("-NoLogo")
            .arg("-NoProfile")
            .arg("-NonInteractive")
            .arg("-ExecutionPolicy")
            .arg("Bypass")
            .arg("-Command")
            .arg(command);
        c
    } else {
        let mut c = Command::new("bash");
        c.arg("-lc").arg(command);
        c
    };
    cmd.current_dir(&cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.shutdown().await;
    }
    match timeout(Duration::from_millis(timeout_ms), child.wait_with_output()).await {
        Ok(Ok(output)) => {
            let mut stdout = String::from_utf8_lossy(&output.stdout).to_string();
            let mut stderr = String::from_utf8_lossy(&output.stderr).to_string();
            if stdout.len() > 8000 {
                stdout.truncate(8000);
                stdout.push_str("\n... (truncated)");
            }
            if stderr.len() > 4000 {
                stderr.truncate(4000);
                stderr.push_str("\n... (truncated)");
            }
            Ok(
                json!({"command": command, "cwd": cwd, "returncode": output.status.code().unwrap_or(-1), "stdout": stdout, "stderr": stderr}),
            )
        }
        Ok(Err(exc)) => Ok(json!({"error": exc.to_string(), "command": command, "cwd": cwd})),
        Err(_) => Ok(
            json!({"error": format!("Command timed out after {}s", timeout_ms / 1000), "command": command, "cwd": cwd}),
        ),
    }
}

async fn resolve_command_cwd(root: &Path, value: Option<&Value>) -> Result<PathBuf> {
    let requested = match value {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) if value.trim().is_empty() => None,
        Some(Value::String(value)) => Some(value.trim()),
        Some(_) => bail!("cwd must be a string"),
    };
    let is_absolute = requested
        .map(|value| Path::new(value).is_absolute())
        .unwrap_or(false);
    let candidate = match requested {
        Some(value) if is_absolute => PathBuf::from(value),
        Some(value) => root.join(value),
        None => root.to_path_buf(),
    };
    let canonical_root = normalize_windows_verbatim_path(
        tokio::fs::canonicalize(root)
            .await
            .with_context(|| format!("workspace does not exist: {}", root.display()))?,
    );
    let resolved = normalize_windows_verbatim_path(
        tokio::fs::canonicalize(&candidate)
            .await
            .with_context(|| format!("cwd does not exist: {}", candidate.display()))?,
    );
    if !is_absolute && !resolved.starts_with(&canonical_root) {
        bail!("cwd escapes workspace: {}", resolved.display());
    }
    if !tokio::fs::metadata(&resolved).await?.is_dir() {
        bail!("cwd is not a directory: {}", resolved.display());
    }
    Ok(resolved)
}

fn shell_command_description() -> &'static str {
    if cfg!(windows) {
        "Run a PowerShell command. Commands start in the workspace root unless cwd selects another directory. Relative cwd values resolve from the workspace; absolute cwd values may point anywhere. Use PowerShell syntax such as Get-ChildItem, $env:NAME='value', and ';' separators; do not use cmd.exe syntax unless explicitly launching cmd.exe."
    } else {
        "Run a Bash command through bash -lc. Commands start in the workspace root unless cwd selects another directory. Relative cwd values resolve from the workspace; absolute cwd values may point anywhere. Use Bash syntax such as ls, export NAME=value, &&, and POSIX-style paths."
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn relative_cwd_is_used_as_the_process_working_directory() {
        let root = tempfile::tempdir().unwrap();
        let nested = root.path().join("nested");
        tokio::fs::create_dir(&nested).await.unwrap();
        let command = if cfg!(windows) {
            "(Get-Location).Path"
        } else {
            "pwd"
        };

        let output = command_impl(
            root.path().to_path_buf(),
            json!({"command": command, "cwd": "nested"}),
        )
        .await
        .unwrap();

        assert_eq!(output["returncode"], 0);
        let reported = PathBuf::from(output["stdout"].as_str().unwrap().trim());
        assert_eq!(
            normalize_windows_verbatim_path(tokio::fs::canonicalize(reported).await.unwrap()),
            normalize_windows_verbatim_path(tokio::fs::canonicalize(nested).await.unwrap())
        );
    }

    #[tokio::test]
    async fn cwd_accepts_absolute_paths_outside_the_workspace_but_rejects_files() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let file = root.path().join("file.txt");
        tokio::fs::write(&file, b"content").await.unwrap();

        let file_error = resolve_command_cwd(root.path(), Some(&json!(file)))
            .await
            .unwrap_err();
        assert!(file_error.to_string().contains("not a directory"));

        let resolved = resolve_command_cwd(root.path(), Some(&json!(outside.path())))
            .await
            .unwrap();
        assert_eq!(
            resolved,
            normalize_windows_verbatim_path(tokio::fs::canonicalize(outside.path()).await.unwrap())
        );
    }

    #[tokio::test]
    async fn cwd_requires_a_string_value() {
        let root = tempfile::tempdir().unwrap();
        let error = resolve_command_cwd(root.path(), Some(&json!(42)))
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "cwd must be a string");
    }
}
