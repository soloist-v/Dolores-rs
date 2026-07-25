use super::config::PfsToolConfig;
use super::runtime::PfsToolRuntime;
use super::utils::{path_ref, pid_stdout_path, required_pid};
use pfs_common::types::format_pid;
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::time::timeout;

pub(super) async fn tail(runtime: PfsToolRuntime, args: Value) -> anyhow::Result<Value> {
    let pid = required_pid(&args)?;
    let stdout_path = pid_stdout_path(&runtime.process_dir, pid).await?;
    let (bytes, lines, since_offset) = tail_args(&runtime.config, &args);
    let tail = tail_file(&runtime.config, &stdout_path, bytes, lines, since_offset).await?;
    Ok(json!({
        "ok": true,
        "action": "tail",
        "pid": format_pid(pid),
        "path": path_ref(&runtime.workspace, &stdout_path),
        "tail": tail,
    }))
}

pub(super) fn tail_args(config: &PfsToolConfig, args: &Value) -> (u64, Option<usize>, Option<u64>) {
    let bytes = args
        .get("bytes")
        .and_then(Value::as_u64)
        .unwrap_or(config.default_tail_bytes)
        .min(config.max_tail_bytes);
    let lines = args
        .get("lines")
        .and_then(Value::as_u64)
        .map(|v| v as usize);
    let since_offset = args.get("since_offset").and_then(Value::as_u64);
    (bytes, lines, since_offset)
}

pub(super) async fn tail_file(
    config: &PfsToolConfig,
    path: &Path,
    bytes: u64,
    lines: Option<usize>,
    since_offset: Option<u64>,
) -> anyhow::Result<Value> {
    let mut file = match tokio::fs::File::open(path).await {
        Ok(file) => file,
        Err(_) => {
            return Ok(json!({
                "content": "",
                "start_offset": 0,
                "end_offset": 0,
                "total_bytes": 0,
                "truncated": false,
                "path": path.to_string_lossy(),
            }));
        }
    };
    let len = file.metadata().await?.len();
    let start = since_offset
        .unwrap_or_else(|| len.saturating_sub(bytes))
        .min(len);
    file.seek(std::io::SeekFrom::Start(start)).await?;
    let read_limit = (len - start).min(config.max_tail_bytes);
    let mut buf = Vec::with_capacity(read_limit as usize);
    let n = timeout(
        Duration::from_secs(5),
        file.take(read_limit).read_to_end(&mut buf),
    )
    .await??;
    let mut content = String::from_utf8_lossy(&buf).to_string();
    if let Some(lines) = lines {
        let all = content.lines().collect::<Vec<_>>();
        let keep_from = all.len().saturating_sub(lines);
        content = all[keep_from..].join("\n");
    }
    Ok(json!({
        "content": content,
        "start_offset": start,
        "end_offset": start + n as u64,
        "total_bytes": len,
        "truncated": start > 0 || (len - start) > n as u64,
        "path": path.to_string_lossy(),
    }))
}
