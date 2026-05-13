use anyhow::Context;
use pfs_common::types::{ProcessStatus, PtySize};
use std::path::Path;
use tokio::io::AsyncWriteExt;

/// Write the initial files for a newly spawned process.
/// All files are written once at creation time (read-only after).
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
    // comm
    write_file(proc_dir, "comm", comm.as_bytes()).await?;

    // cmdline (JSON array)
    let cmdline_json = serde_json::to_vec_pretty(cmdline)?;
    write_file(proc_dir, "cmdline", &cmdline_json).await?;

    // exe_path
    write_file(proc_dir, "exe_path", exe_path.as_bytes()).await?;

    // cwd
    write_file(proc_dir, "cwd", cwd.as_bytes()).await?;

    // root
    let root = if cfg!(windows) { "C:\\" } else { "/" };
    write_file(proc_dir, "root", root.as_bytes()).await?;

    // environ (JSON object)
    let env_map: serde_json::Map<String, serde_json::Value> = environ
        .iter()
        .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
        .collect();
    let environ_json = serde_json::to_vec_pretty(&env_map)?;
    write_file(proc_dir, "environ", &environ_json).await?;

    // start_time
    write_file(proc_dir, "start_time", start_time.as_bytes()).await?;

    // pty_size
    let pty_json = serde_json::to_vec_pretty(pty_size)?;
    write_file(proc_dir, "pty_size", &pty_json).await?;

    // status
    update_status(proc_dir, status).await?;

    // Single combined output stream (stderr merged into stdout by default)
    write_file(proc_dir, "stdout", b"").await?;

    Ok(())
}

/// Update the status file (overwrites entire file)
pub async fn update_status(proc_dir: &Path, status: &ProcessStatus) -> anyhow::Result<()> {
    let json = serde_json::to_vec_pretty(status)?;
    write_file(proc_dir, "status", &json).await
}

/// Update the pty_size file
pub async fn update_pty_size(proc_dir: &Path, size: &PtySize) -> anyhow::Result<()> {
    let json = serde_json::to_vec_pretty(size)?;
    write_file(proc_dir, "pty_size", &json).await
}

/// Append data to a process capture file (`stdout`; legacy `stderr` is not created — merge target is `stdout`).
pub async fn append_output(proc_dir: &Path, file_name: &str, data: &[u8]) -> anyhow::Result<()> {
    let path = proc_dir.join(file_name);
    let mut f = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .await?;
    f.write_all(data).await?;
    f.flush().await?;
    Ok(())
}

/// Helper: write data to a file (create or overwrite)
async fn write_file(dir: &Path, name: &str, data: &[u8]) -> anyhow::Result<()> {
    let path = dir.join(name);
    tokio::fs::write(&path, data)
        .await
        .with_context(|| format!("write {}", path.display()))?;
    Ok(())
}
