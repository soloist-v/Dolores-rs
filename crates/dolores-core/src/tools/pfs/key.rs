use super::runtime::PfsToolRuntime;
use super::utils::{path_ref, pid_stdout_path, required_pid, wait_ms_arg};
use super::wait::wait_and_output;
use anyhow::{anyhow, bail};
use pfs_common::types::format_pid;
use serde_json::{Value, json};

pub(super) fn key_bytes(key: &str) -> anyhow::Result<&'static [u8]> {
    match normalize_key_name(key).as_str() {
        "ctrl-c" => Ok(b"\x03"),
        "ctrl-d" => Ok(b"\x04"),
        "ctrl-z" => Ok(b"\x1a"),
        "ctrl-backslash" => Ok(b"\x1c"),
        "enter" => Ok(b"\n"),
        "tab" => Ok(b"\t"),
        "escape" => Ok(b"\x1b"),
        "backspace" => Ok(b"\x7f"),
        _ => bail!("unsupported terminal key: {key}"),
    }
}

fn normalize_key_name(key: &str) -> String {
    key.trim().to_ascii_lowercase().replace('_', "-")
}

pub(super) async fn key(runtime: PfsToolRuntime, args: Value) -> anyhow::Result<Value> {
    let pid = required_pid(&args)?;
    let key_name = args
        .get("key")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("key is required for terminal key"))?;
    let bytes = key_bytes(key_name)?;
    let ok = runtime
        .manager
        .send(&runtime.proc_base, pid, bytes.to_vec())
        .await;
    if !ok {
        return Ok(json!({"ok": false, "action": "key", "pid": format_pid(pid), "key": key_name}));
    }
    let stdout_path = pid_stdout_path(&runtime.process_dir, pid).await?;
    let output = wait_and_output(
        &runtime,
        pid,
        &stdout_path,
        wait_ms_arg(&runtime.config, &args),
        &args,
    )
    .await?;
    Ok(output.attach_to(json!({
        "ok": true,
        "action": "key",
        "pid": format_pid(pid),
        "key": key_name,
        "path": path_ref(&runtime.workspace, &stdout_path),
    })))
}
