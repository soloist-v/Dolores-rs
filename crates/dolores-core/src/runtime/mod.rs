mod actor;
mod bootstrap;
mod handle;
mod types;

pub use types::{AgentRuntimeOptions, RunId, RunStatus, RuntimeHandle, RuntimeNotification};

use anyhow::{Result, anyhow};
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;
use types::{RuntimeInner, RuntimeLifecycle, RuntimeState};

pub struct AgentRuntime {
    launch_dir: PathBuf,
    options: AgentRuntimeOptions,
    state: Arc<RuntimeState>,
    handle: StdMutex<Option<RuntimeHandle>>,
    join: StdMutex<Option<JoinHandle<()>>>,
    start_error: StdMutex<Option<String>>,
}

impl AgentRuntime {
    pub fn new(options: AgentRuntimeOptions) -> Result<Self> {
        let launch_dir = std::env::current_dir()?;
        Ok(Self::new_from_launch_dir(launch_dir, options))
    }

    pub fn new_from_launch_dir(
        launch_dir: impl Into<PathBuf>,
        options: AgentRuntimeOptions,
    ) -> Self {
        Self {
            launch_dir: launch_dir.into(),
            options,
            state: Arc::new(RuntimeState::new()),
            handle: StdMutex::new(None),
            join: StdMutex::new(None),
            start_error: StdMutex::new(None),
        }
    }

    pub async fn start(&self) -> Result<RuntimeHandle> {
        if self.state.start_cas() {
            return self.start_once().await;
        }
        match self.state.lifecycle() {
            RuntimeLifecycle::Started => self
                .handle
                .lock()
                .expect("runtime handle mutex poisoned")
                .clone()
                .ok_or_else(|| anyhow!("AgentRuntime reached Started without a handle")),
            RuntimeLifecycle::Starting => Err(anyhow!("AgentRuntime is already starting")),
            RuntimeLifecycle::Stopping => Err(anyhow!("AgentRuntime is stopping")),
            RuntimeLifecycle::Stopped => {
                if let Some(error) = self
                    .start_error
                    .lock()
                    .expect("runtime start_error mutex poisoned")
                    .clone()
                {
                    return Err(anyhow!(error));
                }
                Err(anyhow!("AgentRuntime is stopped"))
            }
            RuntimeLifecycle::Idle => Err(anyhow!("AgentRuntime start state changed unexpectedly")),
        }
    }

    async fn start_once(&self) -> Result<RuntimeHandle> {
        let (tx, rx) = mpsc::channel(64);
        let (notifications, _) = broadcast::channel(512);
        let inner = match bootstrap::build_runtime_inner(
            &self.launch_dir,
            self.options.clone(),
            notifications.clone(),
        )
        .await
        {
            Ok(inner) => inner,
            Err(exc) => {
                let message = format!("{exc:#}");
                *self
                    .start_error
                    .lock()
                    .expect("runtime start_error mutex poisoned") = Some(message);
                self.state.stopped_cas(RuntimeLifecycle::Starting);
                return Err(exc);
            }
        };

        let session_id = inner.session_id.clone();
        let handle = RuntimeHandle {
            tx: tx.clone(),
            notifications: notifications.clone(),
            session_id,
            data_home: inner.data_home.clone(),
            run_log: inner.run_log.clone(),
            state: self.state.clone(),
        };
        let join = tokio::spawn(actor::runtime_actor(
            inner,
            rx,
            tx,
            notifications,
            self.state.clone(),
        ));
        *self.handle.lock().expect("runtime handle mutex poisoned") = Some(handle.clone());
        *self.join.lock().expect("runtime join mutex poisoned") = Some(join);
        if !self.state.started_cas() {
            return Err(anyhow!(
                "AgentRuntime failed to transition from Starting to Started"
            ));
        }
        Ok(handle)
    }

    pub fn handle(&self) -> Option<RuntimeHandle> {
        self.handle
            .lock()
            .expect("runtime handle mutex poisoned")
            .clone()
    }

    pub async fn stop(&self) -> Result<()> {
        self.shutdown().await
    }

    pub async fn shutdown(&self) -> Result<()> {
        let Some(handle) = self.handle() else {
            self.state.mark_stopped();
            return Ok(());
        };
        handle.shutdown().await?;
        let join = self
            .join
            .lock()
            .expect("runtime join mutex poisoned")
            .take();
        if let Some(join) = join {
            let _ = join.await;
        }
        Ok(())
    }
}
