use super::expect::parse_expect;
use super::key::key_bytes;
use super::runtime::PfsToolRuntime;
use super::utils::{path_ref, pid_stdout_path, required_pid, stdout_len};
use super::wait::{wait_and_output, wait_for_output};
use anyhow::anyhow;
use pfs_common::types::format_pid;
use serde_json::{Value, json};

pub(super) async fn send(runtime: PfsToolRuntime, args: Value) -> anyhow::Result<Value> {
    let pid = required_pid(&args)?;
    let input = args
        .get("input")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("input is required for terminal send"))?;
    let stdout_path = pid_stdout_path(&runtime.process_dir, pid).await?;
    let expect = parse_expect(args.get("expect"), args.get("expect_regex"))?;
    let expect_start_offset = if expect.is_some() {
        stdout_len(&stdout_path).await?
    } else {
        0
    };
    let ok = runtime
        .manager
        .send(&runtime.proc_base, pid, input.as_bytes().to_vec())
        .await;
    if !ok {
        return Ok(json!({"ok": false, "action": "send", "pid": format_pid(pid)}));
    }
    let key_name = args.get("key").and_then(Value::as_str);
    if let Some(key_name) = key_name {
        let bytes = key_bytes(key_name)?;
        let ok = runtime
            .manager
            .send(&runtime.proc_base, pid, bytes.to_vec())
            .await;
        if !ok {
            return Ok(
                json!({"ok": false, "action": "send", "pid": format_pid(pid), "key": key_name}),
            );
        }
    }
    let waited =
        wait_for_output(&runtime, pid, &args, expect.as_ref(), expect_start_offset).await?;
    let stdout_path = pid_stdout_path(&runtime.process_dir, pid).await?;
    let output = wait_and_output(&runtime, pid, &stdout_path, 0, &args).await?;
    Ok(output.attach_to(json!({
        "ok": true,
        "action": "send",
        "pid": format_pid(pid),
        "path": path_ref(&runtime.workspace, &stdout_path),
        "timed_out": waited.timed_out,
        "expect": waited.expect_result,
        "key": key_name,
        "process_state": waited.process_info.as_ref().map(|info| &info.state),
        "exit_code": waited.process_info.as_ref().and_then(|info| info.exit_code),
    })))
}
