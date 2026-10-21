use super::key;
use super::output;
use super::runtime::PfsToolRuntime;
use super::screen;
use super::send;
use super::spawn;
use super::tail;
use super::utils::{bounded_u16, required_pid};
use super::wait;
use anyhow::{anyhow, bail};
use pfs_common::types::format_pid;
use serde_json::{Value, json};

pub(super) async fn run_pfs_action(runtime: PfsToolRuntime, args: Value) -> anyhow::Result<Value> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("action is required"))?;
    if args.get("render").is_some_and(|value| !value.is_null()) {
        bail!("render is no longer supported; use action=screen or output=screen");
    }
    match action {
        "spawn" | "send" | "wait" | "key" => output::validate_output_args(&args)?,
        "screen" => screen::validate_screen_args(&args)?,
        _ if args.get("output").is_some_and(|value| !value.is_null()) => {
            bail!("output is supported only by spawn, send, wait, and key");
        }
        _ => {}
    }
    match action {
        "spawn" => spawn::spawn(runtime, args).await,
        "send" => send::send(runtime, args).await,
        "wait" => wait::wait(runtime, args).await,
        "key" => key::key(runtime, args).await,
        "tail" => tail::tail(runtime, args).await,
        "screen" => screen::screen(runtime, args).await,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn spawn_can_return_screen_and_screen_action_reads_it_again() {
        let root = std::env::temp_dir().join(format!(
            "dolores-terminal-screen-test-{}",
            uuid::Uuid::now_v7().simple()
        ));
        let workspace = root.join("workspace");
        let process_dir = root.join("processes");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let runtime = PfsToolRuntime::create(workspace, process_dir)
            .await
            .unwrap();

        #[cfg(windows)]
        let (exe, command_args) = ("cmd.exe", json!(["/D", "/C", "echo rendered-tool-output"]));
        #[cfg(unix)]
        let (exe, command_args) = ("sh", json!(["-c", "printf 'rendered-tool-output\\n'"]));

        let response = run_pfs_action(
            runtime.clone(),
            json!({
                "action": "spawn",
                "exe": exe,
                "args": command_args,
                "output": "screen",
                "wait_ms": 5_000,
            }),
        )
        .await
        .unwrap();

        let screen = response.get("screen").unwrap();
        assert!(
            screen
                .get("content")
                .and_then(Value::as_str)
                .is_some_and(|content| content.contains("rendered-tool-output"))
        );
        assert!(screen.get("source_end_offset").is_some());
        assert!(screen.get("start_offset").is_none());
        assert!(screen.get("end_offset").is_none());
        assert!(response.get("tail").is_none());

        let pid = response.get("pid").and_then(Value::as_str).unwrap();
        let screen_response =
            run_pfs_action(runtime.clone(), json!({"action": "screen", "pid": pid}))
                .await
                .unwrap();
        assert_eq!(
            screen_response.get("action").and_then(Value::as_str),
            Some("screen")
        );
        assert!(screen_response.get("screen").is_some());

        let tail_response = run_pfs_action(runtime.clone(), json!({"action": "tail", "pid": pid}))
            .await
            .unwrap();
        let tail = tail_response.get("tail").unwrap();
        assert!(tail.get("start_offset").is_some());
        assert!(tail.get("end_offset").is_some());
        assert!(tail_response.get("screen").is_none());

        runtime.shutdown_graceful().await;
        let _ = tokio::fs::remove_dir_all(root).await;
    }

    #[tokio::test]
    async fn legacy_render_is_rejected_before_spawn() {
        let root = std::env::temp_dir().join(format!(
            "dolores-terminal-render-reject-test-{}",
            uuid::Uuid::now_v7().simple()
        ));
        let workspace = root.join("workspace");
        let process_dir = root.join("processes");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let runtime = PfsToolRuntime::create(workspace, process_dir)
            .await
            .unwrap();

        let result = run_pfs_action(
            runtime.clone(),
            json!({"action": "spawn", "render": "screen"}),
        )
        .await;

        assert!(result.is_err());
        assert!(
            runtime
                .manager
                .list(Some(&runtime.proc_base))
                .await
                .is_empty()
        );
        runtime.shutdown_graceful().await;
        let _ = tokio::fs::remove_dir_all(root).await;
    }
}
