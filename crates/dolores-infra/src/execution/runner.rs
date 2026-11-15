use super::{
    Interpreter, ProcessOutput,
    interpreter::{Backend, InterpreterBackend, ScriptProgram},
    output::{ExcerptBuffer, OutputExcerpt},
    process,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    future::Future,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command,
};

#[derive(Serialize, Deserialize)]
pub(super) struct WorkerRequest {
    pub cwd: PathBuf,
    pub source: PathBuf,
    pub program: ScriptProgram,
    pub gate: PathBuf,
}

#[derive(Debug, Serialize)]
pub struct ScriptResult {
    #[serde(flatten)]
    pub output: ProcessOutput,
    pub cancelled: bool,
    pub interpreter: Interpreter,
    pub cwd: PathBuf,
}

/// Fully resolved invocation. Resolution reads the selected database defaults
/// before preparation; the runner itself performs no installation or discovery.
pub struct ScriptExecution<'a> {
    pub interpreter: Interpreter,
    pub source: &'a str,
    pub executable: PathBuf,
    pub env: BTreeMap<String, String>,
    pub cwd: PathBuf,
    pub artifacts: PathBuf,
    pub timeout: Duration,
}

/// Shared by inherited Tool instances. Each invocation gets a separate worker,
/// working directory, source artifact and process tree; no mutable shell state leaks.
#[derive(Clone)]
pub struct ScriptExecutor {
    program: PathBuf,
    args: Vec<String>,
}

impl ScriptExecutor {
    pub fn new() -> Result<Self> {
        Ok(Self {
            program: std::env::current_exe()?,
            args: vec!["--dolores-script-worker".into()],
        })
    }

    #[cfg(test)]
    pub(crate) fn for_tests() -> Self {
        Self {
            program: std::env::current_exe().unwrap(),
            args: vec![
                "--exact".into(),
                "execution::tests::worker_entry".into(),
                "--nocapture".into(),
            ],
        }
    }

    pub async fn execute(
        &self,
        execution: ScriptExecution<'_>,
        cancelled: impl Future<Output = ()> + Send,
    ) -> Result<ScriptResult> {
        let ScriptExecution {
            interpreter,
            source,
            executable,
            env,
            cwd,
            artifacts,
            timeout,
        } = execution;
        ensure!(source.len() <= 2 * 1024 * 1024, "Script exceeds 2 MiB");
        let (source, program) = Backend {
            interpreter,
            program: executable,
        }
        .prepare(source, &artifacts)?;
        let request = WorkerRequest {
            cwd: cwd.clone(),
            source,
            program,
            gate: artifacts.join("start"),
        };
        let request_path = artifacts.join("request.json");
        write_private(&request_path, &serde_json::to_vec(&request)?)?;
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .envs(env)
            .env("DOLORES_SCRIPT_REQUEST", &request_path)
            .env("DOLORES_SCRIPT_PARENT_PID", std::process::id().to_string())
            .current_dir(&cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if interpreter == Interpreter::Python {
            command
                .env("PYTHONIOENCODING", "utf-8")
                .env("PYTHONUTF8", "1")
                .env_remove("PYTHONHOME");
        }
        process::configure(&mut command);
        let started = std::time::Instant::now();
        let mut child = command.spawn().context("Start script worker")?;
        let mut tree = Some(process::ProcessTree::attach(&child)?);
        let stdout = child.stdout.take().context("Missing script stdout")?;
        let stderr = child.stderr.take().context("Missing script stderr")?;
        write_private(&request.gate, b"")?;
        let wait = async {
            let (status, timed_out, was_cancelled) = tokio::select! {
                biased;
                _ = cancelled => {
                    drop(tree.take());
                    (child.wait().await?, false, true)
                }
                _ = tokio::time::sleep(timeout) => {
                    drop(tree.take());
                    (child.wait().await?, true, false)
                }
                status = child.wait() => (status?, false, false),
            };
            // Terminate detached descendants even after a successful script; they
            // must not keep pipes open or outlive a one-shot invocation.
            drop(tree.take());
            Ok::<_, anyhow::Error>((status, timed_out, was_cancelled))
        };
        let ((status, timed_out, was_cancelled), stdout, stderr) = tokio::try_join!(
            wait,
            drain_stream(stdout, artifacts.join("stdout.log"), 8 * 1024),
            drain_stream(stderr, artifacts.join("stderr.log"), 4 * 1024),
        )?;
        Ok(ScriptResult {
            output: ProcessOutput {
                ok: status.success() && !timed_out && !was_cancelled,
                exit_code: status.code(),
                timed_out,
                wall_time_ms: started.elapsed().as_millis().min(u64::MAX as u128) as u64,
                stdout,
                stderr,
            },
            cancelled: was_cancelled,
            interpreter,
            cwd,
        })
    }
}

pub(super) fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(bytes)?;
    Ok(())
}

async fn drain_stream(
    mut stream: impl AsyncRead + Unpin,
    path: PathBuf,
    limit: usize,
) -> Result<OutputExcerpt> {
    let mut file = tokio::fs::File::create(&path).await?;
    let mut excerpt = ExcerptBuffer::new(limit);
    let mut bytes = [0u8; 16 * 1024];
    loop {
        let read = stream.read(&mut bytes).await?;
        if read == 0 {
            break;
        }
        file.write_all(&bytes[..read]).await?;
        excerpt.push(&bytes[..read]);
    }
    file.flush().await?;
    drop(file);
    let result = excerpt.finish(path.to_string_lossy().into_owned());
    if result.total_bytes == 0 {
        tokio::fs::remove_file(path).await?;
    }
    Ok(result)
}
