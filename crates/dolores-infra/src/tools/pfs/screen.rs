use super::runtime::PfsToolRuntime;
use super::utils::{path_ref, pid_stdout_path, required_pid};
use anyhow::bail;
use pfs_common::types::{Pid, format_pid};
use serde_json::{Value, json};
use std::path::Path;

pub(super) async fn screen(runtime: PfsToolRuntime, args: Value) -> anyhow::Result<Value> {
    validate_screen_args(&args)?;
    let pid = required_pid(&args)?;
    let stdout_path = pid_stdout_path(&runtime.process_dir, pid).await?;
    let screen = screen_value(&runtime, pid, &stdout_path, lines_arg(&args)).await?;
    Ok(json!({
        "ok": true,
        "action": "screen",
        "pid": format_pid(pid),
        "path": path_ref(&runtime.workspace, &stdout_path),
        "screen": screen,
    }))
}

pub(super) fn validate_screen_args(args: &Value) -> anyhow::Result<()> {
    for name in ["bytes", "since_offset", "output", "rows", "cols"] {
        if args.get(name).is_some_and(|value| !value.is_null()) {
            bail!("{name} is not supported by action=screen");
        }
    }
    Ok(())
}

pub(super) async fn screen_value(
    runtime: &PfsToolRuntime,
    pid: Pid,
    path: &Path,
    lines: Option<usize>,
) -> anyhow::Result<Value> {
    let snapshot = runtime
        .manager
        .terminal_screen(&runtime.proc_base, pid)
        .await?;
    let content = crop_lines(snapshot.content, lines);
    let source_total_bytes = tokio::fs::metadata(path)
        .await
        .map(|metadata| metadata.len())
        .unwrap_or(snapshot.source_end_offset)
        .max(snapshot.source_end_offset);
    Ok(json!({
        "content": content,
        "source_end_offset": snapshot.source_end_offset,
        "source_total_bytes": source_total_bytes,
        "rows": snapshot.rows,
        "cols": snapshot.cols,
        "snapshot_source": snapshot.source,
        "replay_exact": snapshot.replay_exact,
        "path": path.to_string_lossy(),
    }))
}

pub(super) fn lines_arg(args: &Value) -> Option<usize> {
    args.get("lines")
        .and_then(Value::as_u64)
        .map(|value| value as usize)
}

fn crop_lines(content: String, lines: Option<usize>) -> String {
    let Some(lines) = lines else {
        return content;
    };
    let all = content.lines().collect::<Vec<_>>();
    let keep_from = all.len().saturating_sub(lines);
    all[keep_from..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_rejects_tail_only_arguments() {
        assert!(validate_screen_args(&json!({"since_offset": 1})).is_err());
        assert!(validate_screen_args(&json!({"bytes": 100})).is_err());
        assert!(validate_screen_args(&json!({"output": "tail"})).is_err());
        assert!(validate_screen_args(&json!({"rows": 40})).is_err());
        assert!(validate_screen_args(&json!({"lines": 2})).is_ok());
    }

    #[test]
    fn crop_lines_applies_to_rendered_screen() {
        assert_eq!(
            crop_lines("one\ntwo\nthree".to_string(), Some(2)),
            "two\nthree"
        );
        assert_eq!(crop_lines("one\ntwo".to_string(), Some(0)), "");
        assert_eq!(crop_lines("one\ntwo".to_string(), None), "one\ntwo");
    }
}
