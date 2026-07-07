use super::key;
use super::runtime::PfsToolRuntime;
use super::send;
use super::spawn;
use super::tail;
use super::utils::{bounded_u16, required_pid};
use super::wait;
use anyhow::anyhow;
use pfs_common::types::format_pid;
use serde_json::{Value, json};

pub(super) async fn run_pfs_action(runtime: PfsToolRuntime, args: Value) -> anyhow::Result<Value> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("action is required"))?;
    match action {
        "spawn" => spawn::spawn(runtime, args).await,
        "send" => send::send(runtime, args).await,
        "wait" => wait::wait(runtime, args).await,
        "key" => key::key(runtime, args).await,
        "tail" => tail::tail(runtime, args).await,
        "status" => status(runtime, args).await,
        "list" => list(runtime).await,
        "stop" => stop(runtime, args).await,
        "resize" => resize(runtime, args).await,
        other => Ok(
            json!({"ok": false, "action": other, "error": format!("unknown terminal action: {other}")}),
        ),
    }
}

async fn status(runtime: PfsToolRuntime, args: Value) -> anyhow::Result<Value> {
    let pid = required_pid(&args)?;
    let info = runtime.manager.get_status(&runtime.proc_base, pid).await;
    Ok(json!({"ok": info.is_some(), "action": "status", "pid": format_pid(pid), "info": info}))
}

async fn list(runtime: PfsToolRuntime) -> anyhow::Result<Value> {
    let processes = runtime.manager.list(Some(&runtime.proc_base)).await;
    Ok(json!({"ok": true, "action": "list", "processes": processes}))
}

async fn stop(runtime: PfsToolRuntime, args: Value) -> anyhow::Result<Value> {
    let pid = required_pid(&args)?;
    let signal = args.get("signal").and_then(Value::as_i64).map(|v| v as i32);
    let ok = runtime.manager.kill(&runtime.proc_base, pid, signal).await;
    Ok(json!({"ok": ok, "action": "stop", "pid": format_pid(pid)}))
}

async fn resize(runtime: PfsToolRuntime, args: Value) -> anyhow::Result<Value> {
    let pid = required_pid(&args)?;
    let rows = bounded_u16(args.get("rows").and_then(Value::as_u64), 24);
    let cols = bounded_u16(args.get("cols").and_then(Value::as_u64), 80);
    let ok = runtime
        .manager
        .resize(&runtime.proc_base, pid, rows, cols)
        .await;
    Ok(json!({"ok": ok, "action": "resize", "pid": format_pid(pid), "rows": rows, "cols": cols}))
}
