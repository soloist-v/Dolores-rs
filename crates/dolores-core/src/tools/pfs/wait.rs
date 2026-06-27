use std::path::Path;
use std::time::Duration;
use serde_json::{json, Value};
use crate::tools::pfs::{parse_expect, pid_stdout_path, required_pid, stdout_len, tail_file, wait_and_tail, wait_for_output};

async fn wait(runtime: PfsToolRuntime, args: Value) -> anyhow::Result<Value> {
    let pid = required_pid(&args)?;
    let stdout_path = pid_stdout_path(&runtime.process_dir, pid).await?;
    let expect = parse_expect(args.get("expect"), args.get("expect_regex"))?;
    let expect_start_offset = if expect.is_some() {
        stdout_len(&stdout_path).await?
    } else {
        0
    };
    let waited =
        wait_for_output(&runtime, pid, &args, expect.as_ref(), expect_start_offset).await?;
    let stdout_path = pid_stdout_path(&runtime.process_dir, pid).await?;
    let tail = wait_and_tail(&runtime.config, &stdout_path, 0, &args).await?;
    Ok(json!({
        "ok": true,
        "action": "wait",
        "pid": format_pid(pid),
        "path": path_ref(&runtime.workspace, &stdout_path),
        "timed_out": waited.timed_out,
        "expect": waited.expect_result,
        "process_state": waited.process_info.as_ref().map(|info| &info.state),
        "exit_code": waited.process_info.as_ref().and_then(|info| info.exit_code),
        "tail": tail,
    }))
}

pub(super) async fn wait_and_tail(
    config: &PfsToolConfig,
    path: &Path,
    wait_ms: u64,
    args: &Value,
) -> anyhow::Result<Value> {
    if wait_ms > 0 {
        tokio::time::sleep(Duration::from_millis(wait_ms)).await;
    }
    let (bytes, lines, since_offset) = tail_args(config, args);
    tail_file(config, path, bytes, lines, since_offset).await
}