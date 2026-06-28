use super::config::PfsToolConfig;
use crate::utils::AsPosixPath;
use anyhow::{anyhow, bail, Context};
use pfs_common::types::{format_pid, parse_pid, Pid};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(super) fn path_ref(workspace: &Path, path: &Path) -> String {
    path.strip_prefix(workspace).unwrap_or(path).as_posix_path()
}

pub(super) async fn resolve_spawn_cwd(
    workspace: &Path,
    cwd: Option<&str>,
) -> anyhow::Result<PathBuf> {
    match cwd {
        Some(value) if Path::new(value).is_absolute() => {
            let resolved = normalize_windows_verbatim_path(
                tokio::fs::canonicalize(value)
                    .await
                    .with_context(|| format!("cwd does not exist: {value}"))?,
            );
            let workspace =
                normalize_windows_verbatim_path(tokio::fs::canonicalize(workspace).await?);
            if !resolved.starts_with(&workspace) {
                bail!("cwd escapes workspace: {}", resolved.display());
            }
            Ok(resolved)
        }
        Some(value) => {
            let candidate = workspace.join(value);
            let resolved = normalize_windows_verbatim_path(
                tokio::fs::canonicalize(&candidate)
                    .await
                    .with_context(|| format!("cwd does not exist: {}", candidate.display()))?,
            );
            let workspace =
                normalize_windows_verbatim_path(tokio::fs::canonicalize(workspace).await?);
            if !resolved.starts_with(&workspace) {
                bail!("cwd escapes workspace: {}", resolved.display());
            }
            Ok(resolved)
        }
        None => tokio::fs::canonicalize(workspace)
            .await
            .map(normalize_windows_verbatim_path)
            .map_err(Into::into),
    }
}

pub(super) fn parse_env(value: Option<&Value>) -> anyhow::Result<Vec<(String, String)>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let obj = value
        .as_object()
        .ok_or_else(|| anyhow!("env must be an object of string values"))?;
    obj.iter()
        .map(|(key, value)| {
            value
                .as_str()
                .map(|value| (key.clone(), value.to_string()))
                .ok_or_else(|| anyhow!("env.{key} must be a string"))
        })
        .collect()
}

pub(super) fn required_pid(args: &Value) -> anyhow::Result<Pid> {
    let text = args
        .get("pid")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("pid is required"))?;
    parse_pid(text).map_err(|err| anyhow!(err))
}

pub(super) fn bounded_u16(value: Option<u64>, default: u16) -> u16 {
    value.unwrap_or(default as u64).min(u16::MAX as u64) as u16
}

pub(crate) fn wait_ms_arg(config: &PfsToolConfig, args: &Value) -> u64 {
    args.get("wait_ms")
        .and_then(Value::as_u64)
        .unwrap_or(config.default_wait_ms)
        .min(config.max_wait_ms)
}

pub(super) async fn stdout_len(path: &Path) -> anyhow::Result<u64> {
    Ok(match tokio::fs::metadata(path).await {
        Ok(metadata) => metadata.len(),
        Err(_) => 0,
    })
}

pub(super) async fn pid_stdout_path(process_dir: &Path, pid: Pid) -> anyhow::Result<PathBuf> {
    let pid = format_pid(pid);
    let candidates = [
        process_dir.join("running").join(&pid).join("stdout"),
        process_dir.join("history").join(&pid).join("stdout"),
        process_dir.join(&pid).join("stdout"),
    ];
    for path in candidates {
        if tokio::fs::try_exists(&path).await? {
            return Ok(path);
        }
    }
    bail!("stdout not found for pid {pid}");
}

pub(super) fn normalize_windows_verbatim_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path
}
