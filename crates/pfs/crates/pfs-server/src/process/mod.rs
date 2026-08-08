//! Child process I/O: Unix uses a real PTY (`pty-process`); Windows uses ConPTY.

use pfs_common::types::ProcessStatus;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub use unix::spawn_process;
#[cfg(windows)]
pub use windows::spawn_process;

/// Messages sent to a running child (stdin bytes or PTY resize).
#[derive(Debug)]
pub enum StdinMessage {
    Data(Vec<u8>),
    Resize {
        rows: u16,
        cols: u16,
        completed: oneshot::Sender<bool>,
    },
}

pub type StdinTx = tokio::sync::mpsc::Sender<StdinMessage>;

/// Handle returned after spawn: OS pid, stdin sink, and supervisor join handle.
pub struct SpawnedProcess {
    pub os_pid: u32,
    pub stdin_tx: StdinTx,
    pub join_handle: tokio::task::JoinHandle<()>,
}

pub(crate) fn final_status_after_exit(
    status: &ProcessStatus,
    exit_code: Option<i32>,
    token: &CancellationToken,
) -> ProcessStatus {
    use pfs_common::types::ProcessState;

    let state = if token.is_cancelled() {
        ProcessState::Killed
    } else {
        ProcessState::Exited
    };

    ProcessStatus {
        state,
        exit_code,
        end_time: Some(chrono::Utc::now()),
        ..status.clone()
    }
}
