use super::runtime::PfsToolRuntime;
use super::utils::{bounded_u16, parse_env, path_ref, pid_stdout_path, resolve_spawn_cwd};
use super::wait::{wait_and_output, wait_for_output};
use anyhow::{Context, anyhow};
use pfs_common::types::{SpawnArgs, format_pid};
use serde_json::{Value, json};
use std::path::Path;

pub(super) async fn spawn(runtime: PfsToolRuntime, args: Value) -> anyhow::Result<Value> {
    let active = runtime.manager.list(Some(&runtime.proc_base)).await;
    if active.len() >= runtime.config.max_active_processes {
        return Ok(json!({
            "ok": false,
            "action": "spawn",
            "error": format!("maximum active process count ({}) reached", runtime.config.max_active_processes)
        }));
    }
    let exe = spawn_exe(&args);
    let cmd_args = args
        .get("args")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    item.as_str()
                        .map(ToOwned::to_owned)
                        .ok_or_else(|| anyhow!("args must contain only strings"))
                })
                .collect::<anyhow::Result<Vec<_>>>()
        })
        .transpose()?
        .unwrap_or_default();
    let cwd =
        resolve_spawn_cwd(&runtime.workspace, args.get("cwd").and_then(Value::as_str)).await?;
    let mut envs = parse_env(args.get("env"))?;
    if runtime.runtimes.available() {
        let (_, prepared) = runtime.runtimes.python(&runtime.workspace, envs.into_iter().collect()).await?;
        envs = prepared.into_iter().collect();
    }
    let rows = bounded_u16(args.get("rows").and_then(Value::as_u64), 24);
    let cols = bounded_u16(args.get("cols").and_then(Value::as_u64), 80);
    let spawn_args = SpawnArgs {
        exe,
        args: cmd_args,
        envs,
        cwd: Some(cwd.to_string_lossy().to_string()),
        name: args
            .get("name")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        rows,
        cols,
    };
    let (pid, os_pid, _) = runtime
        .manager
        .spawn(&runtime.proc_base, spawn_args)
        .await
        .context("failed to spawn terminal process")?;
    let waited = wait_for_output(&runtime, pid, &args, None, 0).await?;
    let stdout_path = pid_stdout_path(&runtime.process_dir, pid).await?;
    let proc_dir = stdout_path
        .parent()
        .ok_or_else(|| anyhow!("stdout path has no parent for pid {}", format_pid(pid)))?;
    let output = wait_and_output(&runtime, pid, &stdout_path, 0, &args).await?;
    Ok(output.attach_to(json!({
        "ok": true,
        "action": "spawn",
        "pid": format_pid(pid),
        "os_pid": os_pid,
        "proc_dir": path_ref(&runtime.workspace, proc_dir),
        "paths": process_paths(&runtime.workspace, proc_dir),
        "process_state": waited.process_info.as_ref().map(|info| &info.state),
        "exit_code": waited.process_info.as_ref().and_then(|info| info.exit_code),
    })))
}

fn process_paths(workspace: &Path, proc_dir: &Path) -> Value {
    json!({
        "proc_dir": workspace_relative(workspace, proc_dir),
        "stdout": path_ref(workspace, &proc_dir.join("stdout")),
        "status": path_ref(workspace, &proc_dir.join("status")),
        "cmdline": path_ref(workspace, &proc_dir.join("cmdline")),
        "cwd": path_ref(workspace, &proc_dir.join("cwd")),
    })
}

fn default_spawn_exe() -> &'static str {
    if cfg!(windows) {
        "powershell.exe"
    } else {
        "bash"
    }
}

fn spawn_exe(args: &Value) -> String {
    match args
        .get("exe")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(exe) => exe.to_string(),
        None => default_spawn_exe().to_string(),
    }
}

fn workspace_relative(workspace: &Path, path: &Path) -> String {
    path_ref(workspace, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawn_exe_uses_platform_default_when_missing_or_empty() {
        assert_eq!(spawn_exe(&json!({})), default_spawn_exe());
        assert_eq!(spawn_exe(&json!({"exe": ""})), default_spawn_exe());
        assert_eq!(spawn_exe(&json!({"exe": "   "})), default_spawn_exe());
    }

    #[test]
    fn spawn_exe_preserves_explicit_executable() {
        assert_eq!(spawn_exe(&json!({"exe": "pwsh"})), "pwsh");
        assert_eq!(spawn_exe(&json!({"exe": "  bash  "})), "bash");
    }
}
