use crate::client::PfsClient;
use crate::proc_base::proc_base_absolute;
use pfs_common::config::ClientConfig;
use pfs_common::protocol::{ListRequest, ListResponse, TYPE_LIST_REQ};
use pfs_common::types::{format_pid, parse_pid, Pid};
use std::collections::HashSet;
use std::path::Path;

pub async fn run(
    server_addr: &str,
    proc_base: &str,
    cwd: &Path,
    pid: Option<Pid>,
    dry_run: bool,
    config: &Option<ClientConfig>,
) -> anyhow::Result<()> {
    let proc_base_dir = proc_base_absolute(cwd, config)?;
    let proc_base_path = std::path::Path::new(&proc_base_dir);
    if !proc_base_path.is_dir() {
        eprintln!("proc directory not found: {}", proc_base_path.display());
        return Ok(());
    }

    let live_pids = live_pids(server_addr, proc_base).await?;

    let removed = if let Some(pid) = pid {
        clean_one(proc_base_path, pid, &live_pids, dry_run).await?
    } else {
        clean_all(proc_base_path, &live_pids, dry_run).await?
    };

    if removed == 0 {
        println!("No removable process directories found.");
    }
    Ok(())
}

async fn live_pids(server_addr: &str, proc_base: &str) -> anyhow::Result<HashSet<Pid>> {
    let req = ListRequest {
        proc_base: Some(proc_base.to_string()),
    };
    let mut client = PfsClient::connect(server_addr).await?;
    let resp: ListResponse = client.request(TYPE_LIST_REQ, &req).await?;
    Ok(resp.processes.iter().map(|p| p.pid).collect())
}

async fn clean_one(
    proc_base_path: &Path,
    pid: Pid,
    live_pids: &HashSet<Pid>,
    dry_run: bool,
) -> anyhow::Result<usize> {
    if live_pids.contains(&pid) {
        anyhow::bail!(
            "refusing to remove process {}: it is still tracked by the server",
            format_pid(pid)
        );
    }

    let mut removed = 0usize;
    for dir in pid_dirs(proc_base_path, pid).await? {
        remove_dir(&dir, dry_run).await?;
        removed += 1;
    }
    if removed == 0 {
        eprintln!("process directory not found for pid {}", format_pid(pid));
    }
    Ok(removed)
}

async fn clean_all(
    proc_base_path: &Path,
    live_pids: &HashSet<Pid>,
    dry_run: bool,
) -> anyhow::Result<usize> {
    let mut removed = 0usize;
    removed += clean_numeric_children(&proc_base_path.join("running"), live_pids, dry_run).await?;
    removed += clean_numeric_children(proc_base_path, live_pids, dry_run).await?;

    let history_dir = proc_base_path.join("history");
    let mut rd = match tokio::fs::read_dir(&history_dir).await {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(removed),
        Err(e) => return Err(e.into()),
    };
    while let Some(ent) = rd.next_entry().await? {
        let path = ent.path();
        if !path.is_dir() {
            continue;
        }
        remove_dir(&path, dry_run).await?;
        removed += 1;
    }
    Ok(removed)
}

async fn clean_numeric_children(
    parent: &Path,
    live_pids: &HashSet<Pid>,
    dry_run: bool,
) -> anyhow::Result<usize> {
    let mut removed = 0usize;
    let mut rd = match tokio::fs::read_dir(parent).await {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e.into()),
    };
    while let Some(ent) = rd.next_entry().await? {
        let path = ent.path();
        if !path.is_dir() {
            continue;
        }
        let name = ent.file_name().to_string_lossy().to_string();
        let Ok(pid) = parse_pid(&name) else {
            continue;
        };
        if live_pids.contains(&pid) {
            continue;
        }
        remove_dir(&path, dry_run).await?;
        removed += 1;
    }
    Ok(removed)
}

async fn pid_dirs(proc_base_path: &Path, pid: Pid) -> anyhow::Result<Vec<std::path::PathBuf>> {
    let mut dirs = Vec::new();
    let pid_name = format_pid(pid);
    let running = proc_base_path.join("running").join(&pid_name);
    if running.is_dir() {
        dirs.push(running);
    }
    let legacy = proc_base_path.join(&pid_name);
    if legacy.is_dir() {
        dirs.push(legacy);
    }
    let legacy_decimal = proc_base_path.join(pid.0.to_string());
    if legacy_decimal.is_dir() {
        dirs.push(legacy_decimal);
    }

    let history_dir = proc_base_path.join("history");
    let mut rd = match tokio::fs::read_dir(&history_dir).await {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(dirs),
        Err(e) => return Err(e.into()),
    };
    let exact = history_dir.join(&pid_name);
    if exact.is_dir() {
        dirs.push(exact);
    }
    let prefix = format!("{pid_name}-");
    let legacy_prefix = format!("{}-", pid.0);
    while let Some(ent) = rd.next_entry().await? {
        let path = ent.path();
        if !path.is_dir() {
            continue;
        }
        let name = ent.file_name().to_string_lossy().to_string();
        if name.starts_with(&prefix) || name.starts_with(&legacy_prefix) {
            dirs.push(path);
        }
    }

    Ok(dirs)
}

async fn remove_dir(path: &Path, dry_run: bool) -> anyhow::Result<()> {
    if dry_run {
        println!("would remove {}", path.display());
    } else {
        tokio::fs::remove_dir_all(path).await?;
        println!("removed {}", path.display());
    }
    Ok(())
}
