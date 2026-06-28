use crate::tools::ToolSpec;
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::time::timeout;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub(crate) const NAME: &'static str = "shell_command";
pub(crate) fn make(root: impl AsRef<Path>) -> ToolSpec {
    let root = root.as_ref();
    let root = root.to_path_buf();
    ToolSpec::new(
        NAME,
        shell_command_description(),
        json!({"command": "string -- shell command", "timeout": "integer optional -- milliseconds, max 120000"}),
        move |args: Value| delete_path_impl(root.clone(), args),
    )
}

async fn delete_path_impl(root: PathBuf, args: Value) -> Result<Value> {
    let command = args
        .get("command")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("command is required"))?;
    let timeout_ms = args
        .get("timeout")
        .and_then(Value::as_u64)
        .unwrap_or(30_000)
        .min(120_000);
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
    cmd.current_dir(&root)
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
                json!({"command": command, "returncode": output.status.code().unwrap_or(-1), "stdout": stdout, "stderr": stderr}),
            )
        }
        Ok(Err(exc)) => Ok(json!({"error": exc.to_string(), "command": command})),
        Err(_) => Ok(
            json!({"error": format!("Command timed out after {}s", timeout_ms / 1000), "command": command}),
        ),
    }
}

fn shell_command_description() -> &'static str {
    if cfg!(windows) {
        "Run a PowerShell command in the workspace root. Use PowerShell syntax such as Get-ChildItem, $env:NAME='value', and ';' separators; do not use cmd.exe syntax unless explicitly launching cmd.exe."
    } else {
        "Run a Bash command in the workspace root through bash -lc. Use Bash syntax such as ls, export NAME=value, &&, and POSIX-style paths."
    }
}
