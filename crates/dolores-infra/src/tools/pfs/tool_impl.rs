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

    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "requires DOLORES_RUNTIME_TEST_DIR from cargo xtask runtimes"]
    async fn bundled_runtime_terminal_python_uses_the_workspace_environment() {
        let temp=tempfile::tempdir().unwrap();
        let workspace=temp.path().join("workspace");
        tokio::fs::create_dir(&workspace).await.unwrap();
        let mut runtime=PfsToolRuntime::create(workspace.clone(),temp.path().join("processes")).await.unwrap();
        runtime.runtimes=crate::runtimes::RuntimeLibrary::at(std::env::var_os("DOLORES_RUNTIME_TEST_DIR").expect("Prepare runtimes first").into());
        let response=run_pfs_action(runtime.clone(),json!({"action":"spawn","exe":"python","args":["-c","import sys;print(sys.prefix)"],"wait_ms":5000,"output":"tail"})).await.unwrap();
        runtime.shutdown_graceful().await;
        assert!(response["tail"]["content"].as_str().unwrap().contains(&workspace.join(".venv").to_string_lossy().to_string()),"{response}");
    }

    #[tokio::test]
    async fn spawn_defaults_to_screen_and_explicit_reads_preserve_their_contracts() {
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
    async fn interactive_actions_default_to_screen_and_allow_explicit_tail() {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("workspace");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let runtime = PfsToolRuntime::create(workspace, root.path().join("processes"))
            .await
            .unwrap();

        #[cfg(windows)]
        let (exe, command_args) = (
            "cmd.exe",
            json!([
                "/D",
                "/Q",
                "/V:ON",
                "/C",
                "echo ready & set /p first= & echo first:!first! & set /p second= & echo second:!second!"
            ]),
        );
        #[cfg(unix)]
        let (exe, command_args) = (
            "sh",
            json!([
                "-c",
                r#"printf '\033[31mready\033[0m\n'; IFS= read -r first; printf 'first:%s\n' "$first"; IFS= read -r second; printf 'second:%s\n' "$second""#
            ]),
        );

        let spawned = run_pfs_action(
            runtime.clone(),
            json!({"action":"spawn","exe":exe,"args":command_args,"wait_ms":0}),
        )
        .await
        .unwrap();
        assert!(spawned.get("screen").is_some());
        assert!(spawned.get("tail").is_none());
        let pid = spawned["pid"].as_str().unwrap();

        let sent = run_pfs_action(
            runtime.clone(),
            json!({"action":"send","pid":pid,"input":"alpha","key":"enter","expect":"first:alpha","wait_ms":5000}),
        )
        .await
        .unwrap();
        assert!(
            sent["screen"]["content"]
                .as_str()
                .unwrap()
                .contains("first:alpha")
        );
        assert!(sent.get("tail").is_none());

        let sent = run_pfs_action(
            runtime.clone(),
            json!({"action":"send","pid":pid,"input":"beta","wait_ms":0}),
        )
        .await
        .unwrap();
        assert!(sent.get("screen").is_some());
        let keyed = run_pfs_action(
            runtime.clone(),
            json!({"action":"key","pid":pid,"key":"enter","wait_ms":0}),
        )
        .await
        .unwrap();
        assert!(keyed.get("screen").is_some());
        assert!(keyed.get("tail").is_none());

        let waited = run_pfs_action(
            runtime.clone(),
            json!({"action":"wait","pid":pid,"wait_ms":5000}),
        )
        .await
        .unwrap();
        let content = waited["screen"]["content"].as_str().unwrap();
        assert!(content.contains("second:beta"));
        assert!(!content.contains('\u{1b}'));
        assert!(waited.get("tail").is_none());

        let raw = run_pfs_action(
            runtime.clone(),
            json!({"action":"wait","pid":pid,"output":"tail","since_offset":0,"wait_ms":0}),
        )
        .await
        .unwrap();
        assert!(raw.get("screen").is_none());
        assert_eq!(raw["tail"]["start_offset"], 0);
        assert!(
            raw["tail"]["content"]
                .as_str()
                .unwrap()
                .contains("second:beta")
        );
        #[cfg(unix)]
        assert!(raw["tail"]["content"].as_str().unwrap().contains('\u{1b}'));

        runtime.shutdown_graceful().await;
    }

    #[tokio::test]
    async fn invalid_output_args_are_rejected_before_spawn() {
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

        for args in [
            json!({"action": "spawn", "render": "screen"}),
            json!({"action": "spawn", "bytes": 100}),
            json!({"action": "spawn", "since_offset": 0}),
            json!({"action": "spawn", "output": "unknown"}),
        ] {
            assert!(run_pfs_action(runtime.clone(), args).await.is_err());
        }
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
