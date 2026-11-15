use super::{interpreter::ScriptProgram, runner::WorkerRequest};
use anyhow::{Context, Result};
use std::{path::PathBuf, process::Stdio, time::Duration};

pub(super) fn run_worker_if_requested() -> bool {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--dolores-script-worker")) {
        return false;
    }
    let result = (|| {
        anyhow::ensure!(args.next().is_none(), "Unexpected script worker arguments");
        run_from_env()
    })();
    let code = match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("Script worker: {error:#}");
            1
        }
    };
    std::process::exit(code);
}

pub(super) fn run_from_env() -> Result<i32> {
    super::process::prepare_script_worker()?;
    let path = PathBuf::from(
        std::env::var_os("DOLORES_SCRIPT_REQUEST").context("Missing script worker request")?,
    );
    let request: WorkerRequest = serde_json::from_slice(&std::fs::read(path)?)?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(run(request))
}

async fn run(request: WorkerRequest) -> Result<i32> {
    tokio::time::timeout(Duration::from_secs(30), async {
        while !request.gate.is_file() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .context("Host did not attach script process scope")?;
    match request.program {
        ScriptProgram::Brush => {
            let source = std::fs::read_to_string(request.source)?;
            Ok(super::run_brush(&source, &request.cwd, [], Default::default()).await? as i32)
        }
        ScriptProgram::Lua => {
            super::lua::run(&request.source)?;
            Ok(0)
        }
        ScriptProgram::External {
            program,
            args,
            source_on_stdin,
        } => {
            let mut command = tokio::process::Command::new(&program);
            command
                .args(args)
                .current_dir(request.cwd)
                .stdin(if source_on_stdin {
                    Stdio::from(std::fs::File::open(request.source)?)
                } else {
                    Stdio::null()
                })
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .kill_on_drop(true);
            // Descendants stay in the enclosing worker's process group / Windows job.
            #[cfg(windows)]
            command.creation_flags(0x08000000);
            let status = command
                .status()
                .await
                .with_context(|| format!("Interpreter unavailable: {}", program.display()))?;
            Ok(status.code().unwrap_or(1))
        }
    }
}
