use super::process_output::{ExcerptBuffer, OutputExcerpt, ProcessOutput};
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
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};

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
                "timeout": "integer optional -- milliseconds, max 120000. Full stdout and stderr are retained as private artifacts."
            }),
            strict: None,
        }
    }

    async fn execute(
        &self,
        args: Value,
        ctx: &ToolInvocationContext,
    ) -> std::result::Result<ToolHandlerOutput, ToolError> {
        Ok(ToolHandlerOutput::Json(
            command_impl(self.root.clone(), ctx, args).await?,
        ))
    }

    fn emoji(&self) -> &'static str {
        "💻"
    }
}

async fn command_impl(root: PathBuf, ctx: &ToolInvocationContext, args: Value) -> Result<Value> {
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
    #[cfg(unix)]
    cmd.process_group(0);
    let started = std::time::Instant::now();
    let mut child = cmd.spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.shutdown().await;
    }
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("failed to capture command stdout"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| anyhow!("failed to capture command stderr"))?;
    let artifact_dir = ctx
        .private_dir
        .creat_attachments_dir(&format!("shell-command-{}", uuid::Uuid::now_v7()))
        .await?;
    let stdout_path = artifact_dir.join("stdout.log");
    let stderr_path = artifact_dir.join("stderr.log");
    let stdout_task = tokio::spawn(drain_stream(stdout, stdout_path.clone(), 8 * 1024));
    let stderr_task = tokio::spawn(drain_stream(stderr, stderr_path.clone(), 4 * 1024));

    let (status, timed_out) = tokio::select! {
        result = child.wait() => (result?, false),
        _ = tokio::time::sleep(Duration::from_millis(timeout_ms)) => {
            terminate_process_tree(&mut child).await?;
            (child.wait().await?, true)
        }
    };
    let stdout = stdout_task.await.context("stdout drain task failed")??;
    let stderr = stderr_task.await.context("stderr drain task failed")??;
    let output = ProcessOutput {
        ok: status.success() && !timed_out,
        exit_code: status.code(),
        timed_out,
        wall_time_ms: started.elapsed().as_millis().min(u64::MAX as u128) as u64,
        stdout,
        stderr,
    };
    let mut value = serde_json::to_value(output)?;
    let object = value
        .as_object_mut()
        .expect("process output serializes as object");
    object.insert("command".to_string(), Value::String(command.to_string()));
    object.insert(
        "cwd".to_string(),
        Value::String(cwd.to_string_lossy().into_owned()),
    );
    Ok(value)
}

async fn drain_stream(
    mut stream: impl AsyncRead + Unpin,
    path: PathBuf,
    excerpt_bytes: usize,
) -> Result<OutputExcerpt> {
    let mut file = tokio::fs::File::create(&path).await?;
    let mut excerpt = ExcerptBuffer::new(excerpt_bytes);
    let mut buffer = [0u8; 16 * 1024];
    loop {
        let read = stream.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read]).await?;
        excerpt.push(&buffer[..read]);
    }
    file.flush().await?;
    drop(file);
    let output = excerpt.finish(path.to_string_lossy().into_owned());
    if output.total_bytes == 0 {
        match tokio::fs::remove_file(&path).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(output)
}

async fn terminate_process_tree(child: &mut Child) -> Result<()> {
    let Some(pid) = child.id() else {
        let _ = child.start_kill();
        return Ok(());
    };
    #[cfg(windows)]
    {
        let status = Command::new("taskkill.exe")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .await;
        if !status.is_ok_and(|status| status.success()) {
            child.start_kill()?;
        }
    }
    #[cfg(unix)]
    {
        let status = Command::new("kill")
            .args(["-TERM", &format!("-{pid}")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
        if !status.is_ok_and(|status| status.success()) {
            child.start_kill()?;
        }
    }
    Ok(())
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

        let ctx = ToolInvocationContext {
            private_dir: crate::storage::PrivateDir::new(root.path().join("private")),
            ..ToolInvocationContext::for_tool(NAME)
        };
        let output = command_impl(
            root.path().to_path_buf(),
            &ctx,
            json!({"command": command, "cwd": "nested"}),
        )
        .await
        .unwrap();

        assert_eq!(output["exit_code"], 0);
        let reported = PathBuf::from(output["stdout"]["content"].as_str().unwrap().trim());
        assert_eq!(
            normalize_windows_verbatim_path(tokio::fs::canonicalize(reported).await.unwrap()),
            normalize_windows_verbatim_path(tokio::fs::canonicalize(nested).await.unwrap())
        );
    }

    #[tokio::test]
    async fn large_output_is_streamed_to_an_artifact_and_excerpted() {
        let root = tempfile::tempdir().unwrap();
        let ctx = ToolInvocationContext {
            private_dir: crate::storage::PrivateDir::new(root.path().join("private")),
            ..ToolInvocationContext::for_tool(NAME)
        };
        let command = if cfg!(windows) {
            "[Console]::Out.Write(('x' * 20000))"
        } else {
            "printf '%020000d' 0 | tr '0' x"
        };
        let output = command_impl(root.path().to_path_buf(), &ctx, json!({"command": command}))
            .await
            .unwrap();
        assert_eq!(output["stdout"]["total_bytes"], 20_000);
        assert_eq!(output["stdout"]["truncated"], true);
        let path = PathBuf::from(output["stdout"]["path"].as_str().unwrap());
        assert_eq!(tokio::fs::metadata(path).await.unwrap().len(), 20_000);
    }

    #[tokio::test]
    async fn empty_output_omits_and_removes_its_artifact() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("empty.log");

        let output = drain_stream(tokio::io::empty(), path.clone(), 1024)
            .await
            .unwrap();

        assert_eq!(output.total_bytes, 0);
        assert_eq!(output.path, None);
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn timeout_terminates_and_reaps_the_process() {
        let root = tempfile::tempdir().unwrap();
        let ctx = ToolInvocationContext {
            private_dir: crate::storage::PrivateDir::new(root.path().join("private")),
            ..ToolInvocationContext::for_tool(NAME)
        };
        let command = if cfg!(windows) {
            "Start-Sleep -Seconds 30"
        } else {
            "sleep 30"
        };
        let started = std::time::Instant::now();
        let output = command_impl(
            root.path().to_path_buf(),
            &ctx,
            json!({"command": command, "timeout": 50}),
        )
        .await
        .unwrap();
        assert_eq!(output["timed_out"], true);
        assert_eq!(output["ok"], false);
        assert!(started.elapsed() < Duration::from_secs(5));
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
