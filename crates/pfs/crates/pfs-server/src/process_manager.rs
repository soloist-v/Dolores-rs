use crate::child_signal;
use crate::file_writer;
use crate::group::{
    archive_process_dir_sync, workspace_orphan_scan_sync, workspace_stale_cleanup_sync,
    GroupManager, ProcessHandle,
};
use crate::process;
use crate::terminal::{self, TerminalScreenSnapshot};
use anyhow::Context;
use pfs_common::types::{
    format_pid, Pid, ProcessInfo, ProcessState, ProcessStatus, PtySize, SpawnArgs,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Central process manager
pub struct ProcessManager {
    pub group_manager: GroupManager,
}

impl ProcessManager {
    pub fn new() -> Self {
        Self {
            group_manager: GroupManager::new(),
        }
    }

    /// Periodic non-realtime guardrail: reap handles whose OS process disappeared
    /// even though normal per-process supervision did not finish yet.
    pub fn spawn_liveness_sweeper(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let pm = self.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(10));
            loop {
                interval.tick().await;
                pm.reap_dead_processes_once().await;
            }
        })
    }

    async fn reap_dead_processes_once(&self) {
        let handles = self.group_manager.snapshot_all_running().await;
        for h in handles {
            if h.os_pid == 0 || os_process_alive(h.os_pid) {
                continue;
            }

            tracing::warn!(
                "liveness sweep: pfs_pid={} os_pid={} is gone; cleaning handle",
                h.pid,
                h.os_pid
            );
            h.token.cancel();

            let maybe_join = {
                let mut lk = h.supervise.lock().await;
                lk.take()
            };
            if let Some(mut join) = maybe_join {
                if tokio::time::timeout(std::time::Duration::from_secs(2), &mut join)
                    .await
                    .is_err()
                {
                    tracing::warn!(
                        "liveness sweep: supervisor for pfs_pid={} did not stop; aborting task",
                        h.pid
                    );
                    join.abort();
                    let _ = join.await;
                }
            }

            if let Err(e) = mark_running_status_error(&h.proc_dir, "orphan").await {
                tracing::warn!(
                    "liveness sweep: could not mark {} as orphan: {e}",
                    h.proc_dir.display()
                );
            }
            if let Err(e) = archive_process_dir(&h.proc_base, &h.proc_dir).await {
                tracing::warn!(
                    "liveness sweep: could not archive {}: {e}",
                    h.proc_dir.display()
                );
            }
            let group = self.group_manager.get_or_create(&h.proc_base).await;
            let _ = group.remove(h.pid).await;
        }
    }

    /// Marks `running` rows on disk whose OS PID no longer exists (per registered workspace).
    pub async fn mark_orphan_process_dirs(&self) {
        let dirs = self.group_manager.snapshot_workspace_dirs().await;
        match tokio::task::spawn_blocking(move || orphan_scan_many(&dirs)).await {
            Ok(Ok(updated)) => {
                if updated > 0 {
                    tracing::warn!("marked {} orphan process status file(s)", updated);
                }
            }
            Ok(Err(e)) => tracing::error!("orphan scan: {e}"),
            Err(e) => tracing::error!("orphan scan task: {e}"),
        }
    }

    /// Archive exited/non-live `running/{pid}/` dirs (per registered workspace).
    pub async fn cleanup_stale_snapshot_dirs(&self) {
        let dirs = self.group_manager.snapshot_workspace_dirs().await;
        match tokio::task::spawn_blocking(move || stale_cleanup_many(&dirs)).await {
            Ok(Ok(removed)) => {
                if removed > 0 {
                    tracing::info!(
                        "startup: archived {removed} stale process director(ies) under proc workspaces"
                    );
                }
            }
            Ok(Err(e)) => tracing::error!("stale dir cleanup: {e}"),
            Err(e) => tracing::error!("stale dir cleanup task: {e}"),
        }
    }

    /// SIGINT / best-effort Ctrl+C, wait 5s, then force kill; archive process dirs and map entries.
    pub async fn shutdown_graceful(&self) {
        use std::time::Duration;

        let handles = self.group_manager.snapshot_all_running().await;
        if handles.is_empty() {
            tracing::info!("shutdown: no in-memory supervised processes");
            return;
        }

        tracing::info!(
            "shutdown: interrupting {} supervised process(es) (Ctrl-C / SIGINT, then 5s grace)…",
            handles.len()
        );
        for h in &handles {
            child_signal::try_interrupt_child(h.os_pid);
        }

        tokio::time::sleep(Duration::from_secs(5)).await;

        for h in &handles {
            if os_process_alive(h.os_pid) {
                tracing::warn!(
                    "shutdown: os_pid={} still alive after grace — forcing terminate",
                    h.os_pid
                );
                child_signal::force_kill_child(h.os_pid);
            }
        }

        for h in &handles {
            h.token.cancel();
        }
        tokio::time::sleep(Duration::from_millis(300)).await;

        for h in handles.iter() {
            let jh = {
                let mut lk = h.supervise.lock().await;
                lk.take()
            };
            if let Some(j) = jh {
                let _ = j.await;
            }
            if let Err(e) = archive_process_dir(&h.proc_base, &h.proc_dir).await {
                tracing::warn!("shutdown: could not archive {}: {e}", h.proc_dir.display());
            }
            let g = self.group_manager.get_or_create(&h.proc_base).await;
            let _ = g.remove(h.pid).await;
        }

        tracing::info!("shutdown: supervised children archived and handles cleaned");
    }

    pub async fn spawn(
        &self,
        proc_base: &str,
        mut args: SpawnArgs,
    ) -> anyhow::Result<(Pid, u32, String)> {
        args.rows = args.rows.max(1);
        args.cols = args.cols.max(1);
        let group = self.group_manager.get_or_create(proc_base).await;
        let proc_base_owned = group.proc_base_key.clone();
        let pid = loop {
            let pid = Pid(uuid::Uuid::new_v4().as_u128());
            let proc_dir = group.running_dir().join(format_pid(pid));
            if group.get(pid).await.is_none() && !proc_dir.exists() {
                break pid;
            }
        };
        let pid_name = format_pid(pid);

        let name = args.name.clone().unwrap_or_else(|| {
            Path::new(&args.exe)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| args.exe.clone())
        });

        let mut command = vec![args.exe.clone()];
        command.extend(args.args.clone());

        let running_dir = group.running_dir();
        let proc_dir = running_dir.join(&pid_name);
        if proc_dir.exists() {
            let meta = std::fs::symlink_metadata(&proc_dir)
                .with_context(|| format!("stat existing process path {}", proc_dir.display()))?;
            if meta.is_dir() {
                std::fs::remove_dir_all(&proc_dir).with_context(|| {
                    format!("remove existing process directory {}", proc_dir.display())
                })?;
            } else {
                std::fs::remove_file(&proc_dir).with_context(|| {
                    format!("remove existing process path {}", proc_dir.display())
                })?;
            }
        }
        std::fs::create_dir_all(&proc_dir)
            .with_context(|| format!("create process directory {}", proc_dir.display()))?;

        let proc_dir_str = proc_dir.to_string_lossy().to_string();

        let cwd = args
            .cwd
            .clone()
            .or_else(|| {
                std::env::current_dir()
                    .ok()
                    .map(|p| p.to_string_lossy().to_string())
            })
            .unwrap_or_else(|| ".".to_string());

        let exe_path = which::which(&args.exe)
            .map(|p: PathBuf| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| args.exe.clone());

        let start_time = chrono::Utc::now();
        let status = ProcessStatus {
            pid,
            os_pid: 0,
            state: ProcessState::Running,
            exit_code: None,
            start_time,
            end_time: None,
            proc_base: proc_base_owned.clone(),
            signal: None,
        };

        let pty_size = PtySize {
            rows: args.rows,
            cols: args.cols,
        };

        file_writer::write_initial_files(
            &proc_dir,
            &name,
            &command,
            &exe_path,
            &cwd,
            &args.envs,
            &start_time.to_rfc3339(),
            &pty_size,
            &status,
        )
        .await
        .with_context(|| format!("write initial process files under {}", proc_dir.display()))?;

        let terminal = terminal::shared_virtual_terminal(args.rows, args.cols);
        terminal::write_initial_resize_event(&proc_dir, args.rows, args.cols)
            .await
            .with_context(|| {
                format!("write initial terminal event under {}", proc_dir.display())
            })?;

        let token = tokio_util::sync::CancellationToken::new();
        let spawned = match process::spawn_process(
            args,
            proc_dir.clone(),
            status.clone(),
            token.clone(),
            terminal.clone(),
        )
        .await
        {
            Ok(spawned) => spawned,
            Err(error) => {
                if let Err(mark_error) = mark_running_status_error(&proc_dir, "spawn_failed").await
                {
                    tracing::warn!(
                        "could not mark failed spawn {} as error: {mark_error}",
                        proc_dir.display()
                    );
                }
                if let Err(archive_error) = archive_process_dir(&proc_base_owned, &proc_dir).await {
                    tracing::warn!(
                        "could not archive failed spawn dir {}: {archive_error}",
                        proc_dir.display()
                    );
                }
                return Err(error)
                    .with_context(|| format!("spawn child process for {}", command.join(" ")));
            }
        };

        let updated_status = ProcessStatus {
            os_pid: spawned.os_pid,
            ..status
        };
        file_writer::update_status(&proc_dir, &updated_status).await?;

        let supervise_mx = ProcessHandle::new_supervise_mutex();
        {
            let mut lk = supervise_mx.lock().await;
            *lk = Some(spawned.join_handle);
        }

        let handle = Arc::new(ProcessHandle {
            pid,
            os_pid: spawned.os_pid,
            name,
            command: command.clone(),
            proc_base: proc_base_owned.clone(),
            proc_dir,
            stdin_tx: spawned.stdin_tx,
            terminal,
            token,
            start_time,
            supervise: supervise_mx.clone(),
        });

        group.insert(pid, handle.clone()).await;

        let gc_group = group.clone();
        let cleanup_pid = pid;
        let os_pid_spawned = spawned.os_pid;
        let h_cleanup = handle;
        tokio::spawn(async move {
            let jh = {
                let mut lk = h_cleanup.supervise.lock().await;
                lk.take()
            };
            if let Some(j) = jh {
                let _ = j.await;
            }
            if let Err(e) = archive_process_dir(&h_cleanup.proc_base, &h_cleanup.proc_dir).await {
                tracing::warn!(
                    "could not archive process dir {}: {e}",
                    h_cleanup.proc_dir.display()
                );
            }
            let _ = gc_group.remove(cleanup_pid).await;
        });

        tracing::info!(
            "spawned process {} (os_pid={}) under proc_base '{}'",
            pid,
            os_pid_spawned,
            proc_base_owned
        );

        Ok((pid, os_pid_spawned, proc_dir_str))
    }

    pub async fn send(&self, proc_base: &str, pid: Pid, data: Vec<u8>) -> bool {
        let group = self.group_manager.get_or_create(proc_base).await;
        if let Some(handle) = group.get(pid).await {
            handle
                .stdin_tx
                .send(process::StdinMessage::Data(data))
                .await
                .is_ok()
        } else {
            false
        }
    }

    pub async fn list(&self, proc_base: Option<&str>) -> Vec<ProcessInfo> {
        self.group_manager.list_all(proc_base).await
    }

    pub async fn kill(&self, proc_base: &str, pid: Pid, signal: Option<i32>) -> bool {
        let group = self.group_manager.get_or_create(proc_base).await;
        group.kill(pid, signal).await
    }

    pub async fn get_status(&self, proc_base: &str, pid: Pid) -> Option<ProcessInfo> {
        let group = self.group_manager.get_or_create(proc_base).await;
        if let Some(handle) = group.get(pid).await {
            Some(ProcessInfo {
                pid: handle.pid,
                name: handle.name.clone(),
                command: handle.command.clone(),
                state: ProcessState::Running,
                exit_code: None,
                start_time: handle.start_time,
                end_time: None,
                proc_base: handle.proc_base.clone(),
                proc_dir: handle.proc_dir.to_string_lossy().to_string(),
                os_pid: handle.os_pid,
            })
        } else {
            let Some(proc_dir) = resolved_pid_dir(proc_base, pid) else {
                return None;
            };
            let status_path = proc_dir.join("status");
            if status_path.exists() {
                if let Ok(content) = std::fs::read_to_string(&status_path) {
                    if let Ok(status) = serde_json::from_str::<ProcessStatus>(&content) {
                        let comm_path = proc_dir.join("comm");
                        let name = std::fs::read_to_string(&comm_path)
                            .unwrap_or_default()
                            .trim()
                            .to_string();
                        let cmdline_path = proc_dir.join("cmdline");
                        let command: Vec<String> = std::fs::read_to_string(&cmdline_path)
                            .ok()
                            .and_then(|s| serde_json::from_str(&s).ok())
                            .unwrap_or_default();
                        return Some(ProcessInfo {
                            pid: status.pid,
                            name,
                            command,
                            state: status.state,
                            exit_code: status.exit_code,
                            start_time: status.start_time,
                            end_time: status.end_time,
                            proc_base: status.proc_base,
                            proc_dir: proc_dir.to_string_lossy().to_string(),
                            os_pid: status.os_pid,
                        });
                    }
                }
            }
            None
        }
    }

    pub async fn resize(&self, proc_base: &str, pid: Pid, rows: u16, cols: u16) -> bool {
        let rows = rows.max(1);
        let cols = cols.max(1);
        let group = self.group_manager.get_or_create(proc_base).await;
        if let Some(handle) = group.get(pid).await {
            let (completed, receiver) = tokio::sync::oneshot::channel();
            if handle
                .stdin_tx
                .send(process::StdinMessage::Resize {
                    rows,
                    cols,
                    completed,
                })
                .await
                .is_err()
            {
                return false;
            }
            matches!(
                tokio::time::timeout(std::time::Duration::from_secs(5), receiver).await,
                Ok(Ok(true))
            )
        } else {
            false
        }
    }

    pub async fn terminal_screen(
        &self,
        proc_base: &str,
        pid: Pid,
    ) -> anyhow::Result<TerminalScreenSnapshot> {
        let group = self.group_manager.get_or_create(proc_base).await;
        if let Some(handle) = group.get(pid).await {
            return Ok(handle.terminal.lock().await.snapshot());
        }
        let proc_dir = resolved_pid_dir(proc_base, pid)
            .with_context(|| format!("process {} was not found", format_pid(pid)))?;
        terminal::load_or_replay_snapshot(&proc_dir).await
    }
}

/// Resolve `running/{pid}/`, legacy `{proc_base}/{pid}/`, or `history/{pid}` path.
fn resolved_pid_dir(proc_base: &str, pid: Pid) -> Option<PathBuf> {
    let base = Path::new(proc_base);
    let pid_name = format_pid(pid);
    let candidates = [
        base.join("running").join(&pid_name),
        base.join(&pid_name),
        base.join(pid.0.to_string()),
    ];
    for child in candidates {
        if child.is_dir() {
            return Some(child.canonicalize().unwrap_or(child));
        }
    }

    let canon_base = base.canonicalize().ok()?;
    let candidates = [
        canon_base.join("running").join(&pid_name),
        canon_base.join(&pid_name),
        canon_base.join(pid.0.to_string()),
    ];
    for child in candidates {
        if child.is_dir() {
            return Some(child);
        }
    }

    latest_history_dir(&canon_base, pid)
}

fn latest_history_dir(proc_base: &Path, pid: Pid) -> Option<PathBuf> {
    let pid_name = format_pid(pid);
    let exact = proc_base.join("history").join(&pid_name);
    if exact.is_dir() {
        return Some(exact);
    }

    let prefix = format!("{pid_name}-");
    let legacy_prefix = format!("{}-", pid.0);
    let mut matches = Vec::new();
    let rd = std::fs::read_dir(proc_base.join("history")).ok()?;
    for entry in rd.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with(&prefix) || name.starts_with(&legacy_prefix) {
            matches.push((name, path));
        }
    }
    matches.sort_by(|a, b| a.0.cmp(&b.0));
    matches.pop().map(|(_, path)| path)
}

fn stale_cleanup_many(dirs: &[PathBuf]) -> std::io::Result<usize> {
    let mut n = 0usize;
    for d in dirs {
        n += workspace_stale_cleanup_sync(d)?;
    }
    Ok(n)
}

fn orphan_scan_many(dirs: &[PathBuf]) -> std::io::Result<usize> {
    let mut n = 0usize;
    for d in dirs {
        n += workspace_orphan_scan_sync(d)?;
    }
    Ok(n)
}

async fn archive_process_dir(proc_base: &str, proc_dir: &Path) -> std::io::Result<PathBuf> {
    let proc_base = PathBuf::from(proc_base);
    let proc_dir = proc_dir.to_path_buf();
    tokio::task::spawn_blocking(move || archive_process_dir_sync(&proc_base, &proc_dir))
        .await
        .map_err(std::io::Error::other)?
}

async fn mark_running_status_error(proc_dir: &Path, signal: &str) -> std::io::Result<()> {
    let status_path = proc_dir.join("status");
    let content = match tokio::fs::read_to_string(&status_path).await {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut status = match serde_json::from_str::<ProcessStatus>(&content) {
        Ok(status) => status,
        Err(_) => return Ok(()),
    };
    if status.state != ProcessState::Running {
        return Ok(());
    }
    status.state = ProcessState::Error;
    status.end_time = Some(chrono::Utc::now());
    status.signal = Some(signal.to_string());
    let json = serde_json::to_vec_pretty(&status).map_err(std::io::Error::other)?;
    tokio::fs::write(status_path, json).await
}

pub(crate) fn os_process_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        unsafe {
            if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                let _ = CloseHandle(h);
                true
            } else {
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pfs_common::types::{ProcessState, SpawnArgs};

    #[tokio::test]
    async fn failed_spawn_is_archived_as_error() {
        let root = std::env::temp_dir().join(format!(
            "pfs-spawn-fail-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let workspace = root.join("workspace");
        let proc_base = root.join("processes");
        std::fs::create_dir_all(&workspace).unwrap();

        let manager = ProcessManager::new();
        let result = manager
            .spawn(
                &proc_base.to_string_lossy(),
                SpawnArgs {
                    exe: format!(
                        "missing-pfs-spawn-test-exe-{}",
                        uuid::Uuid::new_v4().simple()
                    ),
                    args: Vec::new(),
                    envs: Vec::new(),
                    cwd: Some(workspace.to_string_lossy().to_string()),
                    name: None,
                    rows: 24,
                    cols: 80,
                },
            )
            .await;

        assert!(result.is_err());
        let running = proc_base.join("running");
        let running_entries = std::fs::read_dir(&running)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(running_entries.is_empty());

        let history = proc_base.join("history");
        let history_entries = std::fs::read_dir(&history)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        assert_eq!(history_entries.len(), 1);
        let status_text = std::fs::read_to_string(history_entries[0].join("status")).unwrap();
        let status = serde_json::from_str::<ProcessStatus>(&status_text).unwrap();
        assert_eq!(status.state, ProcessState::Error);
        assert_eq!(status.signal.as_deref(), Some("spawn_failed"));
        assert!(status.end_time.is_some());

        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn completed_process_keeps_exact_rendered_screen() {
        let root = std::env::temp_dir().join(format!(
            "pfs-terminal-screen-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let workspace = root.join("workspace");
        let proc_base = root.join("processes");
        std::fs::create_dir_all(&workspace).unwrap();

        #[cfg(windows)]
        let (exe, args) = (
            "cmd.exe".to_string(),
            vec![
                "/D".to_string(),
                "/C".to_string(),
                "echo rendered-screen".to_string(),
            ],
        );
        #[cfg(unix)]
        let (exe, args) = (
            "sh".to_string(),
            vec!["-c".to_string(), "printf 'rendered-screen\\n'".to_string()],
        );

        let manager = ProcessManager::new();
        let (pid, _, _) = manager
            .spawn(
                &proc_base.to_string_lossy(),
                SpawnArgs {
                    exe,
                    args,
                    envs: Vec::new(),
                    cwd: Some(workspace.to_string_lossy().to_string()),
                    name: None,
                    rows: 24,
                    cols: 80,
                },
            )
            .await
            .unwrap();

        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let info = manager.get_status(&proc_base.to_string_lossy(), pid).await;
            if info
                .as_ref()
                .is_some_and(|info| info.state != ProcessState::Running)
            {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "process did not finish before test deadline"
            );
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }

        let snapshot = manager
            .terminal_screen(&proc_base.to_string_lossy(), pid)
            .await
            .unwrap();
        assert!(snapshot.content.contains("rendered-screen"));
        assert!(snapshot.replay_exact);

        let archived = resolved_pid_dir(&proc_base.to_string_lossy(), pid).unwrap();
        let stdout_len = std::fs::metadata(archived.join("stdout")).unwrap().len();
        assert_eq!(snapshot.source_end_offset, stdout_len);
        assert!(archived.join("terminal_screen.json").is_file());
        assert!(archived.join("terminal_events.jsonl").is_file());

        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn resize_updates_live_terminal_and_persisted_event() {
        let root = std::env::temp_dir().join(format!(
            "pfs-terminal-resize-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let workspace = root.join("workspace");
        let proc_base = root.join("processes");
        std::fs::create_dir_all(&workspace).unwrap();

        #[cfg(windows)]
        let (exe, args) = ("cmd.exe".to_string(), vec!["/D".to_string()]);
        #[cfg(unix)]
        let (exe, args) = ("sh".to_string(), Vec::new());

        let manager = ProcessManager::new();
        let (pid, _, proc_dir) = manager
            .spawn(
                &proc_base.to_string_lossy(),
                SpawnArgs {
                    exe,
                    args,
                    envs: Vec::new(),
                    cwd: Some(workspace.to_string_lossy().to_string()),
                    name: None,
                    rows: 24,
                    cols: 80,
                },
            )
            .await
            .unwrap();

        assert!(
            manager
                .resize(&proc_base.to_string_lossy(), pid, 40, 100)
                .await
        );
        let snapshot = manager
            .terminal_screen(&proc_base.to_string_lossy(), pid)
            .await
            .unwrap();
        assert_eq!((snapshot.rows, snapshot.cols), (40, 100));
        let events =
            std::fs::read_to_string(Path::new(&proc_dir).join("terminal_events.jsonl")).unwrap();
        assert!(events.contains("\"rows\":40"));
        assert!(events.contains("\"cols\":100"));

        assert!(
            manager
                .send(&proc_base.to_string_lossy(), pid, b"exit\n".to_vec())
                .await
        );
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while manager
            .get_status(&proc_base.to_string_lossy(), pid)
            .await
            .is_some_and(|info| info.state == ProcessState::Running)
        {
            assert!(tokio::time::Instant::now() < deadline);
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }

        let _ = std::fs::remove_dir_all(root);
    }
}
