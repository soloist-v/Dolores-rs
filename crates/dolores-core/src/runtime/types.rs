use crate::agent::{AgentFactory, AgentLogger, AgentManager, AgentRunResult, AutonomousAgent};
use crate::storage::{DataHome, RunLog};
use crate::tools::pfs::PfsToolRuntime;
use anyhow::{anyhow, Result};
use rig_core::{message::UserContent, OneOrMany};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, AtomicU8, Ordering},
    Arc,
};
use tokio::sync::{broadcast, mpsc, oneshot, Mutex};
use tokio::task::JoinHandle;
use uuid::Uuid;

pub type RunId = String;

pub(crate) fn new_run_id() -> RunId {
    Uuid::new_v4().simple().to_string()
}

#[derive(Clone, Default)]
pub struct AgentRuntimeOptions {
    pub data_home: Option<PathBuf>,
    pub workspace: Option<PathBuf>,
    pub config: Option<PathBuf>,
    pub session: Option<String>,
    pub session_name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    Completed,
    Interrupted,
    Error,
}

#[derive(Debug, Clone)]
pub enum RuntimeNotification {
    Started {
        session_id: String,
    },
    Stopped {
        session_id: String,
    },
    RunStarted {
        session_id: String,
        run_id: RunId,
    },
    RunFinished {
        session_id: String,
        run_id: RunId,
        status: RunStatus,
        final_answer: Option<String>,
    },
    AgentEvent {
        session_id: String,
        event_type: String,
    },
    DataChanged {
        session_id: String,
        entity_kind: Option<String>,
        entity_id: Option<String>,
        seq: Option<i64>,
    },
    Error {
        session_id: String,
        message: String,
    },
}

#[derive(Clone)]
pub struct RuntimeHandle {
    pub(super) tx: mpsc::Sender<RuntimeCommand>,
    pub(super) notifications: broadcast::Sender<RuntimeNotification>,
    pub(super) session_id: String,
    pub(super) data_home: DataHome,
    pub(super) run_log: RunLog,
    pub(super) state: Arc<RuntimeState>,
    pub(super) join: Arc<Mutex<Option<JoinHandle<()>>>>,
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuntimeLifecycle {
    Idle = 0,
    Starting = 1,
    Started = 2,
    Stopping = 3,
    Stopped = 4,
}

pub(crate) struct RuntimeState {
    lifecycle: AtomicU8,
    running: AtomicBool,
}

pub(crate) struct RuntimeInner {
    pub(crate) agent: Arc<Mutex<AutonomousAgent>>,
    pub(crate) factory: AgentFactory,
    pub(crate) data_home: DataHome,
    pub(crate) run_log: RunLog,
    pub(crate) session_id: String,
    pub(crate) session_dir: PathBuf,
    pub(crate) private_dir: PathBuf,
    pub(crate) pfs_runtime: PfsToolRuntime,
    pub(crate) agent_manager: AgentManager,
    pub(crate) agent_logger: AgentLogger,
}

pub(super) struct ActiveRun {
    pub(super) run_id: RunId,
    pub(super) join: JoinHandle<()>,
    pub(super) stop_requested: Arc<AtomicBool>,
}

pub(crate) enum RuntimeCommand {
    SendInput {
        run_id: RunId,
        input: OneOrMany<UserContent>,
        max_turns: usize,
        started: oneshot::Sender<Result<RunId>>,
        finished: Option<oneshot::Sender<Result<AgentRunResult>>>,
    },
    Interrupt {
        reply: oneshot::Sender<Result<()>>,
    },
    SetModel {
        model_id: String,
        reply: oneshot::Sender<Result<()>>,
    },
    ResetFromUserChatItem {
        item_id: i64,
        reply: oneshot::Sender<Result<Option<String>>>,
    },
    Shutdown {
        reply: oneshot::Sender<Result<()>>,
    },
    RunFinished {
        run_id: RunId,
        result: crate::Result<AgentRunResult>,
        finished: Option<oneshot::Sender<Result<AgentRunResult>>>,
    },
}

impl RuntimeLifecycle {
    fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Idle,
            1 => Self::Starting,
            2 => Self::Started,
            3 => Self::Stopping,
            _ => Self::Stopped,
        }
    }
}

impl RuntimeState {
    pub(crate) fn new() -> Self {
        Self {
            lifecycle: AtomicU8::new(RuntimeLifecycle::Idle as u8),
            running: AtomicBool::new(false),
        }
    }

    pub(crate) fn lifecycle(&self) -> RuntimeLifecycle {
        RuntimeLifecycle::from_u8(self.lifecycle.load(Ordering::Acquire))
    }

    pub(crate) fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    fn cas(&self, from: RuntimeLifecycle, to: RuntimeLifecycle) -> bool {
        self.lifecycle
            .compare_exchange(from as u8, to as u8, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    pub(crate) fn start_cas(&self) -> bool {
        self.cas(RuntimeLifecycle::Idle, RuntimeLifecycle::Starting)
    }

    pub(crate) fn started_cas(&self) -> bool {
        self.cas(RuntimeLifecycle::Starting, RuntimeLifecycle::Started)
    }

    pub(crate) fn stop_cas(&self) -> bool {
        self.cas(RuntimeLifecycle::Started, RuntimeLifecycle::Stopping)
    }

    pub(crate) fn stopped_cas(&self, from: RuntimeLifecycle) -> bool {
        self.cas(from, RuntimeLifecycle::Stopped)
    }

    pub(crate) fn mark_stopped(&self) -> bool {
        self.running.store(false, Ordering::Release);
        self.lifecycle
            .swap(RuntimeLifecycle::Stopped as u8, Ordering::AcqRel)
            != RuntimeLifecycle::Stopped as u8
    }

    pub(crate) fn begin_run(&self) -> Result<()> {
        match self.lifecycle() {
            RuntimeLifecycle::Started => {}
            RuntimeLifecycle::Idle => return Err(anyhow!("AgentRuntime is not started")),
            RuntimeLifecycle::Starting => return Err(anyhow!("AgentRuntime is starting")),
            RuntimeLifecycle::Stopping => return Err(anyhow!("AgentRuntime is stopping")),
            RuntimeLifecycle::Stopped => return Err(anyhow!("AgentRuntime is stopped")),
        }
        self.running
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| anyhow!("AgentRuntime is busy running another input"))?;
        Ok(())
    }

    pub(crate) fn finish_run(&self) {
        self.running.store(false, Ordering::Release);
    }
}
