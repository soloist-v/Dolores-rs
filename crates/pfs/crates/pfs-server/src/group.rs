use pfs_common::types::{parse_pid, Pid, ProcessInfo, ProcessState, ProcessStatus};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::RwLock;

use crate::{child_signal, process::StdinTx, terminal::SharedVirtualTerminal};

/// Join handle for supervise task; drained on shutdown/cleanup races.
pub type SuperviseJoin = tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>;

/// Runtime handle for a running process
pub struct ProcessHandle {
    pub pid: Pid,
    pub os_pid: u32,
    pub name: String,
    pub command: Vec<String>,
    /// Canonical path string of parent `proc/` directory.
    pub proc_base: String,
    pub proc_dir: PathBuf,
    pub stdin_tx: StdinTx,
    pub terminal: SharedVirtualTerminal,
    pub token: tokio_util::sync::CancellationToken,
    pub start_time: chrono::DateTime<chrono::Utc>,
    /// Supervise I/O/join (`take` joined on shutdown cleanup).
    pub supervise: Arc<SuperviseJoin>,
}

impl ProcessHandle {
    pub fn new_supervise_mutex() -> Arc<SuperviseJoin> {
        Arc::new(SuperviseJoin::new(None))
    }
}

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        if self.os_pid != 0 && os_process_alive(self.os_pid) {
            tracing::warn!(
                "dropping live pfs process handle; force-killing pfs_pid={} os_pid={}",
                self.pid,
                self.os_pid
            );
            child_signal::force_kill_child(self.os_pid);
            let _ = mark_status_killed_sync(&self.proc_dir, "handle_drop");
        }

        if self.proc_dir.exists() {
            if let Err(exc) = archive_process_dir_sync(Path::new(&self.proc_base), &self.proc_dir) {
                tracing::warn!(
                    "dropping pfs process handle: could not archive {}: {exc}",
                    self.proc_dir.display()
                );
            }
        }
    }
}

/// One client `proc/` workspace ({proc_base}); running children are `running/{pid}/`.
pub struct Group {
    pub proc_base_key: String,
    pub proc_dir: std::path::PathBuf,
    processes: RwLock<HashMap<Pid, Arc<ProcessHandle>>>,
}

impl Group {
    pub fn new(proc_base_key: String, proc_dir: std::path::PathBuf) -> Self {
        Self {
            proc_base_key,
            proc_dir,
            processes: RwLock::new(HashMap::new()),
        }
    }

    pub fn running_dir(&self) -> PathBuf {
        self.proc_dir.join("running")
    }

    pub async fn insert(&self, pid: Pid, handle: Arc<ProcessHandle>) {
        self.processes.write().await.insert(pid, handle);
    }

    pub async fn remove(&self, pid: Pid) -> Option<Arc<ProcessHandle>> {
        self.processes.write().await.remove(&pid)
    }

    pub async fn get(&self, pid: Pid) -> Option<Arc<ProcessHandle>> {
        self.processes.read().await.get(&pid).cloned()
    }

    pub async fn list(&self) -> Vec<ProcessInfo> {
        let procs = self.processes.read().await;
        procs
            .values()
            .map(|h| ProcessInfo {
                pid: h.pid,
                name: h.name.clone(),
                command: h.command.clone(),
                state: pfs_common::types::ProcessState::Running,
                exit_code: None,
                start_time: h.start_time,
                end_time: None,
                proc_base: h.proc_base.clone(),
                proc_dir: h.proc_dir.to_string_lossy().to_string(),
                os_pid: h.os_pid,
            })
            .collect()
    }

    pub async fn snapshot_handles(&self) -> Vec<std::sync::Arc<ProcessHandle>> {
        self.processes.read().await.values().cloned().collect()
    }

    pub async fn kill(&self, pid: Pid, signal: Option<i32>) -> bool {
        #[cfg(windows)]
        let _ = signal;
        if let Some(handle) = self.processes.read().await.get(&pid) {
            handle.token.cancel();

            #[cfg(unix)]
            {
                let sig = signal.unwrap_or(libc::SIGTERM);
                unsafe {
                    let _ = libc::kill(handle.os_pid as libc::pid_t, sig);
                }
            }

            #[cfg(windows)]
            {
                unsafe {
                    use windows::Win32::System::Threading::{
                        OpenProcess, TerminateProcess, PROCESS_TERMINATE,
                    };
                    if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, handle.os_pid) {
                        let _ = TerminateProcess(h, 1);
                        let _ = windows::Win32::Foundation::CloseHandle(h);
                    }
                }
            }

            true
        } else {
            false
        }
    }
}

/// Manages process workspaces keyed by canonical `proc_base` path string.
pub struct GroupManager {
    workspaces: RwLock<HashMap<String, Arc<Group>>>,
    /// Workspaces that already had startup maintenance (orphan/stale) once.
    maintained: Mutex<HashSet<String>>,
}

impl GroupManager {
    pub fn new() -> Self {
        Self {
            workspaces: RwLock::new(HashMap::new()),
            maintained: Mutex::new(HashSet::new()),
        }
    }

    fn normalize_proc_base(proc_base: &str) -> (String, std::path::PathBuf) {
        let path = std::path::PathBuf::from(proc_base);
        let _ = std::fs::create_dir_all(&path);
        let canonical = path.canonicalize().unwrap_or(path);
        let canonical = normalize_windows_verbatim(canonical);
        let _ = std::fs::create_dir_all(canonical.join("running"));
        let _ = std::fs::create_dir_all(canonical.join("history"));
        let key = canonical.to_string_lossy().into_owned();
        (key, canonical)
    }

    /// Canonical workspace key without creating directories (for list filters).
    fn filter_canonical_path(proc_base: &str) -> Option<std::path::PathBuf> {
        std::path::PathBuf::from(proc_base)
            .canonicalize()
            .ok()
            .map(normalize_windows_verbatim)
    }

    /// Get or create workspace for this client `proc/` directory.
    pub async fn get_or_create(&self, proc_base: &str) -> Arc<Group> {
        let (key, dir) = Self::normalize_proc_base(proc_base);
        {
            let map = self.workspaces.read().await;
            if let Some(g) = map.get(&key) {
                return g.clone();
            }
        }
        let group = Arc::new(Group::new(key.clone(), dir));
        self.workspaces
            .write()
            .await
            .insert(key.clone(), group.clone());

        let run_maint = {
            let mut m = self.maintained.lock().unwrap();
            m.insert(key)
        };
        if run_maint {
            let base_path = group.proc_dir.clone();
            if let Err(e) = tokio::task::spawn_blocking(move || {
                let _ = workspace_orphan_scan_sync(&base_path);
                let _ = workspace_stale_cleanup_sync(&base_path);
            })
            .await
            {
                tracing::warn!("workspace maintenance task failed: {e}");
            }
        }

        group
    }

    /// Directories of every registered workspace (for global shutdown / scans).
    pub async fn snapshot_workspace_dirs(&self) -> Vec<std::path::PathBuf> {
        let map = self.workspaces.read().await;
        map.values().map(|g| g.proc_dir.clone()).collect()
    }

    /// List processes currently tracked in this server's memory.
    pub async fn list_all(&self, proc_base_filter: Option<&str>) -> Vec<ProcessInfo> {
        let map = self.workspaces.read().await;
        let mut result = Vec::new();
        for g in map.values() {
            if let Some(filter) = proc_base_filter {
                let Some(filter_path) = Self::filter_canonical_path(filter) else {
                    continue;
                };
                if g.proc_dir != filter_path {
                    continue;
                }
            }
            result.extend(g.list().await);
        }
        result.sort_by(|a, b| {
            a.proc_base
                .cmp(&b.proc_base)
                .then_with(|| a.pid.cmp(&b.pid))
        });
        result
    }

    pub async fn snapshot_all_running(&self) -> Vec<Arc<ProcessHandle>> {
        let map = self.workspaces.read().await;
        let mut out = Vec::new();
        for g in map.values() {
            out.extend(g.snapshot_handles().await);
        }
        out
    }
}

pub fn workspace_stale_cleanup_sync(proc_base: &Path) -> std::io::Result<usize> {
    use std::fs;
    let _ = fs::create_dir_all(proc_base.join("running"));
    let _ = fs::create_dir_all(proc_base.join("history"));

    let mut archived = 0usize;
    for proc_dir in candidate_running_dirs(proc_base)? {
        let status_path = proc_dir.join("status");
        let should_archive = match fs::read_to_string(&status_path) {
            Ok(content) => match serde_json::from_str::<ProcessStatus>(&content) {
                Ok(status) => match status.state {
                    pfs_common::types::ProcessState::Running => {
                        let stale = status.os_pid == 0 || !os_process_alive(status.os_pid);
                        if stale {
                            let signal = if status.os_pid == 0 {
                                "stale_os_pid_0"
                            } else {
                                "stale_orphan"
                            };
                            let _ = mark_status_error_sync(&proc_dir, signal);
                        }
                        stale
                    }
                    pfs_common::types::ProcessState::Exited
                    | pfs_common::types::ProcessState::Killed
                    | pfs_common::types::ProcessState::Error => true,
                },
                Err(_) => true,
            },
            Err(_) => true,
        };
        if should_archive {
            archive_process_dir_sync(proc_base, &proc_dir)?;
            archived += 1;
        }
    }
    Ok(archived)
}

fn mark_status_killed_sync(proc_dir: &Path, signal: &str) -> std::io::Result<()> {
    update_running_status_sync(proc_dir, ProcessState::Killed, signal)
}

fn mark_status_error_sync(proc_dir: &Path, signal: &str) -> std::io::Result<()> {
    update_running_status_sync(proc_dir, ProcessState::Error, signal)
}

fn update_running_status_sync(
    proc_dir: &Path,
    state: ProcessState,
    signal: &str,
) -> std::io::Result<()> {
    use std::fs;

    let status_path = proc_dir.join("status");
    let content = match fs::read_to_string(&status_path) {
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
    status.state = state;
    status.end_time = Some(chrono::Utc::now());
    status.signal = Some(signal.to_string());
    let json = serde_json::to_vec_pretty(&status).map_err(std::io::Error::other)?;
    fs::write(status_path, json)
}

pub fn workspace_orphan_scan_sync(proc_base: &Path) -> std::io::Result<usize> {
    use std::fs;
    let _ = fs::create_dir_all(proc_base.join("running"));
    let _ = fs::create_dir_all(proc_base.join("history"));

    let mut updated = 0usize;
    for proc_dir in candidate_running_dirs(proc_base)? {
        let status_path = proc_dir.join("status");
        let Ok(content) = fs::read_to_string(&status_path) else {
            continue;
        };
        let Ok(mut status) = serde_json::from_str::<ProcessStatus>(&content) else {
            continue;
        };
        if status.state != pfs_common::types::ProcessState::Running {
            continue;
        }
        if status.os_pid == 0 {
            status.state = pfs_common::types::ProcessState::Error;
            status.end_time = Some(chrono::Utc::now());
            status.signal = Some("orphan_os_pid_0".to_string());
            if let Ok(json) = serde_json::to_vec_pretty(&status) {
                fs::write(&status_path, json)?;
                updated += 1;
            }
            continue;
        }
        if os_process_alive(status.os_pid) {
            continue;
        }
        status.state = pfs_common::types::ProcessState::Error;
        status.end_time = Some(chrono::Utc::now());
        status.signal = Some("orphan".to_string());
        if let Ok(json) = serde_json::to_vec_pretty(&status) {
            fs::write(&status_path, json)?;
            updated += 1;
        }
    }
    Ok(updated)
}

pub fn archive_process_dir_sync(proc_base: &Path, proc_dir: &Path) -> std::io::Result<PathBuf> {
    use std::fs;

    if !proc_dir.exists() {
        return Ok(proc_dir.to_path_buf());
    }

    let history_dir = proc_base.join("history");
    fs::create_dir_all(&history_dir)?;

    let pid = proc_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "unknown".to_string());
    let base_name = pid;
    let mut target = history_dir.join(&base_name);
    let mut suffix = 1usize;
    while target.exists() {
        suffix += 1;
        target = history_dir.join(format!("{base_name}-{suffix}"));
    }

    fs::rename(proc_dir, &target)?;
    Ok(target)
}

fn candidate_running_dirs(proc_base: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut dirs = Vec::new();
    collect_numeric_child_dirs(&proc_base.join("running"), &mut dirs)?;
    collect_numeric_child_dirs(proc_base, &mut dirs)?;
    Ok(dirs)
}

fn collect_numeric_child_dirs(parent: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if parse_pid(&name).is_ok() {
            out.push(path);
        }
    }
    Ok(())
}

fn os_process_alive(pid: u32) -> bool {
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

#[cfg(windows)]
fn normalize_windows_verbatim(path: std::path::PathBuf) -> std::path::PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        std::path::PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        std::path::PathBuf::from(rest)
    } else {
        path
    }
}

#[cfg(not(windows))]
fn normalize_windows_verbatim(path: std::path::PathBuf) -> std::path::PathBuf {
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use pfs_common::types::{format_pid, ProcessState};

    #[test]
    fn process_handle_drop_archives_running_directory() {
        let root =
            std::env::temp_dir().join(format!("pfs-drop-test-{}", uuid::Uuid::new_v4().simple()));
        let proc_base = root.join("processes");
        let pid = Pid(uuid::Uuid::new_v4().as_u128());
        let proc_dir = proc_base.join("running").join(format_pid(pid));
        std::fs::create_dir_all(&proc_dir).unwrap();
        let status = ProcessStatus {
            pid,
            os_pid: 0,
            state: ProcessState::Running,
            exit_code: None,
            start_time: chrono::Utc::now(),
            end_time: None,
            proc_base: proc_base.to_string_lossy().to_string(),
            signal: None,
        };
        std::fs::write(
            proc_dir.join("status"),
            serde_json::to_vec_pretty(&status).unwrap(),
        )
        .unwrap();

        {
            let (stdin_tx, _stdin_rx) = tokio::sync::mpsc::channel(1);
            let _handle = ProcessHandle {
                pid,
                os_pid: 0,
                name: "test".into(),
                command: vec!["test".into()],
                proc_base: proc_base.to_string_lossy().to_string(),
                proc_dir: proc_dir.clone(),
                stdin_tx,
                terminal: crate::terminal::shared_virtual_terminal(24, 80),
                token: tokio_util::sync::CancellationToken::new(),
                start_time: status.start_time,
                supervise: ProcessHandle::new_supervise_mutex(),
            };
        }

        assert!(!proc_dir.exists());
        assert!(proc_base.join("history").join(format_pid(pid)).is_dir());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn stale_cleanup_archives_running_status_with_zero_os_pid() {
        let root = std::env::temp_dir().join(format!(
            "pfs-stale-zero-pid-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let proc_base = root.join("processes");
        let pid = Pid(uuid::Uuid::new_v4().as_u128());
        let proc_dir = proc_base.join("running").join(format_pid(pid));
        std::fs::create_dir_all(&proc_dir).unwrap();
        let status = ProcessStatus {
            pid,
            os_pid: 0,
            state: ProcessState::Running,
            exit_code: None,
            start_time: chrono::Utc::now(),
            end_time: None,
            proc_base: proc_base.to_string_lossy().to_string(),
            signal: None,
        };
        std::fs::write(
            proc_dir.join("status"),
            serde_json::to_vec_pretty(&status).unwrap(),
        )
        .unwrap();

        let archived = workspace_stale_cleanup_sync(&proc_base).unwrap();

        assert_eq!(archived, 1);
        assert!(!proc_dir.exists());
        let archived_dir = proc_base.join("history").join(format_pid(pid));
        assert!(archived_dir.is_dir());
        let status_text = std::fs::read_to_string(archived_dir.join("status")).unwrap();
        let status = serde_json::from_str::<ProcessStatus>(&status_text).unwrap();
        assert_eq!(status.state, ProcessState::Error);
        assert_eq!(status.signal.as_deref(), Some("stale_os_pid_0"));
        assert!(status.end_time.is_some());
        let _ = std::fs::remove_dir_all(root);
    }
}
