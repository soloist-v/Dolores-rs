use crate::client::PfsClient;
use anyhow::Context;
use pfs_common::protocol::*;
use pfs_common::types::{format_pid, Pid, SpawnArgs};
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;

pub async fn run(
    server_addr: &str,
    proc_base: &str,
    exe: String,
    args: Vec<String>,
    envs: Vec<String>,
    cwd: Option<String>,
    name: Option<String>,
    rows: u16,
    cols: u16,
    wait: Option<f64>,
) -> anyhow::Result<()> {
    validate_wait(wait)?;

    let env_pairs: Vec<(String, String)> = envs
        .iter()
        .filter_map(|e| {
            let mut parts = e.splitn(2, '=');
            let k = parts.next()?.to_string();
            let v = parts.next().unwrap_or("").to_string();
            Some((k, v))
        })
        .collect();

    let spawn_args = SpawnArgs {
        exe,
        args,
        envs: env_pairs,
        cwd,
        name,
        rows,
        cols,
    };

    let req = SpawnRequest {
        proc_base: proc_base.to_string(),
        args: spawn_args,
    };

    let mut client = PfsClient::connect(server_addr).await?;
    let resp: SpawnResponse = client.request(TYPE_SPAWN_REQ, &req).await?;

    println!("Process started:");
    println!("  PID:       {}", format_pid(resp.pid));
    println!("  Proc base: {}", proc_base);
    println!("  Directory: {}", resp.proc_dir);
    println!("  OS PID:    {}", resp.os_pid);

    if let Some(seconds) = wait.filter(|seconds| *seconds > 0.0) {
        tokio::time::sleep(std::time::Duration::from_secs_f64(seconds)).await;
        print_stdout_snapshot(proc_base, resp.pid, &resp.proc_dir, seconds).await?;
    }

    Ok(())
}

fn validate_wait(wait: Option<f64>) -> anyhow::Result<()> {
    let Some(seconds) = wait else {
        return Ok(());
    };
    if !seconds.is_finite() || seconds < 0.0 {
        anyhow::bail!("--wait must be a non-negative finite number of seconds");
    }
    if seconds > 3600.0 {
        anyhow::bail!("--wait must be 3600 seconds or less");
    }
    Ok(())
}

async fn print_stdout_snapshot(
    proc_base: &str,
    pid: Pid,
    proc_dir: &str,
    seconds: f64,
) -> anyhow::Result<()> {
    let Some(stdout_path) = stdout_snapshot_path(proc_base, pid, proc_dir).await? else {
        println!();
        println!("--- stdout after {}s ---", format_seconds(seconds));
        println!("stdout file not found yet");
        return Ok(());
    };

    let data = tokio::fs::read(&stdout_path)
        .await
        .with_context(|| format!("read stdout snapshot {}", stdout_path.display()))?;

    println!();
    println!("--- stdout after {}s ---", format_seconds(seconds));
    if data.is_empty() {
        println!("(empty)");
        return Ok(());
    }

    let mut stdout = tokio::io::stdout();
    stdout.write_all(&data).await?;
    if !data.ends_with(b"\n") {
        stdout.write_all(b"\n").await?;
    }
    stdout.flush().await?;
    Ok(())
}

async fn stdout_snapshot_path(
    proc_base: &str,
    pid: Pid,
    proc_dir: &str,
) -> anyhow::Result<Option<PathBuf>> {
    let direct = PathBuf::from(proc_dir).join("stdout");
    if direct.is_file() {
        return Ok(Some(direct));
    }

    let running = Path::new(proc_base)
        .join("running")
        .join(format_pid(pid))
        .join("stdout");
    if running.is_file() {
        return Ok(Some(running));
    }

    latest_history_stdout(proc_base, pid).await
}

async fn latest_history_stdout(proc_base: &str, pid: Pid) -> anyhow::Result<Option<PathBuf>> {
    let history_dir = Path::new(proc_base).join("history");
    let mut rd = match tokio::fs::read_dir(&history_dir).await {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };

    let pid_name = format_pid(pid);
    let exact = history_dir.join(&pid_name).join("stdout");
    if exact.is_file() {
        return Ok(Some(exact));
    }

    let prefix = format!("{pid_name}-");
    let legacy_prefix = format!("{}-", pid.0);
    let mut matches = Vec::new();
    while let Some(ent) = rd.next_entry().await? {
        let path = ent.path();
        if !path.is_dir() {
            continue;
        }
        let name = ent.file_name().to_string_lossy().to_string();
        if name.starts_with(&prefix) || name.starts_with(&legacy_prefix) {
            matches.push((name, path.join("stdout")));
        }
    }
    matches.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(matches
        .into_iter()
        .rev()
        .map(|(_, path)| path)
        .find(|path| path.is_file()))
}

fn format_seconds(seconds: f64) -> String {
    if seconds.fract() == 0.0 {
        format!("{}", seconds as u64)
    } else {
        format!("{seconds:.3}").trim_end_matches('0').to_string()
    }
}
