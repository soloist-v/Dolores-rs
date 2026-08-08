use anyhow::Context;
use pfs_common::types::{ProcessStatus, PtySize};
use std::path::Path;

/// Write the initial files for a newly spawned process.
pub async fn write_initial_files(
    proc_dir: &Path,
    comm: &str,
    cmdline: &[String],
    exe_path: &str,
    cwd: &str,
    environ: &[(String, String)],
    start_time: &str,
    pty_size: &PtySize,
    status: &ProcessStatus,
) -> anyhow::Result<()> {
    write_file(proc_dir, "comm", comm.as_bytes()).await?;

    let cmdline_json = serde_json::to_vec_pretty(cmdline)?;
    write_file(proc_dir, "cmdline", &cmdline_json).await?;

    write_file(proc_dir, "exe_path", exe_path.as_bytes()).await?;
    write_file(proc_dir, "cwd", cwd.as_bytes()).await?;

    let root = if cfg!(windows) { "C:\\" } else { "/" };
    write_file(proc_dir, "root", root.as_bytes()).await?;

    let env_map: serde_json::Map<String, serde_json::Value> = environ
        .iter()
        .map(|(key, value)| (key.clone(), serde_json::Value::String(value.clone())))
        .collect();
    let environ_json = serde_json::to_vec_pretty(&env_map)?;
    write_file(proc_dir, "environ", &environ_json).await?;

    write_file(proc_dir, "start_time", start_time.as_bytes()).await?;

    let pty_json = serde_json::to_vec_pretty(pty_size)?;
    write_file(proc_dir, "pty_size", &pty_json).await?;

    update_status(proc_dir, status).await?;

    // PTY stderr is merged into this raw, authoritative output stream.
    write_file(proc_dir, "stdout", b"").await?;

    Ok(())
}

pub async fn update_status(proc_dir: &Path, status: &ProcessStatus) -> anyhow::Result<()> {
    let json = serde_json::to_vec_pretty(status)?;
    write_file(proc_dir, "status", &json).await
}

pub async fn update_pty_size(proc_dir: &Path, size: &PtySize) -> anyhow::Result<()> {
    let json = serde_json::to_vec_pretty(size)?;
    write_file(proc_dir, "pty_size", &json).await
}

async fn write_file(dir: &Path, name: &str, data: &[u8]) -> anyhow::Result<()> {
    let path = dir.join(name);
    tokio::fs::write(&path, data)
        .await
        .with_context(|| format!("write {}", path.display()))?;
    Ok(())
}
