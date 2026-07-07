use super::config::PfsToolConfig;
use super::expect::{parse_expect, ExpectResult, EXPECT_POLL_MS};
use super::runtime::PfsToolRuntime;
use super::tail::{tail_args, tail_file};
use super::utils::{path_ref, pid_stdout_path, required_pid, stdout_len, wait_ms_arg};
use pfs_common::types::{format_pid, Pid, ProcessInfo, ProcessState};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

pub(super) struct OutputWaitResult {
    pub(super) expect_result: Option<ExpectResult>,
    pub(super) timed_out: bool,
    pub(super) process_info: Option<ProcessInfo>,
}

pub(super) async fn wait(runtime: PfsToolRuntime, args: Value) -> anyhow::Result<Value> {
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

pub(super) async fn wait_for_output(
    runtime: &PfsToolRuntime,
    pid: Pid,
    args: &Value,
    expect: Option<&crate::tools::pfs::expect::ExpectPattern>,
    expect_start_offset: u64,
) -> anyhow::Result<OutputWaitResult> {
    let wait_ms = wait_ms_arg(&runtime.config, args);
    let deadline = tokio::time::Instant::now() + Duration::from_millis(wait_ms);
    loop {
        let expect_result = if let Some(expect) = expect {
            Some(
                crate::tools::pfs::expect::scan_pid_expect(
                    &runtime.process_dir,
                    pid,
                    expect_start_offset,
                    expect,
                )
                .await?,
            )
        } else {
            None
        };
        let process_info = runtime.manager.get_status(&runtime.proc_base, pid).await;
        let process_ended = process_info
            .as_ref()
            .is_some_and(|info| info.state != ProcessState::Running);
        let matched = expect_result
            .as_ref()
            .is_some_and(|result| result.match_count > 0);
        let now = tokio::time::Instant::now();
        if matched || process_ended || wait_ms == 0 || now >= deadline {
            return Ok(OutputWaitResult {
                expect_result,
                timed_out: expect.is_some() && !matched && !process_ended && wait_ms > 0,
                process_info,
            });
        }
        let remaining = deadline.saturating_duration_since(now);
        tokio::time::sleep(remaining.min(Duration::from_millis(EXPECT_POLL_MS))).await;
    }
}
