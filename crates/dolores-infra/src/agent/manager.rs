//! Product index only. The core runtime owns execution, inboxes and cancellation;
//! there is no second control mailbox or product-specific run state machine.
use crate::{
    Result,
    agent::{AgentRunResult, AutonomousAgent},
    model::{ModelProfile, RigCompletionModel},
};
use dolores_core::agent::{
    InputReceipt, InputSubmission, RunHandle, RunLimits, RunState, StopReason, StopReceipt,
};
use rig_core::message::UserContent;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::watch;

#[derive(Clone, Default)]
pub struct AgentManager {
    agents: Arc<Mutex<HashMap<String, AgentHandle>>>,
    runtime: dolores_core::agent::AgentRuntime,
}
#[derive(Clone)]
pub struct WeakAgentManager {
    agents: std::sync::Weak<Mutex<HashMap<String, AgentHandle>>>,
    runtime: dolores_core::agent::WeakAgentRuntime,
}
impl WeakAgentManager {
    pub fn upgrade(&self) -> Result<AgentManager> {
        Ok(AgentManager {
            runtime: self.runtime.upgrade()?,
            agents: self
                .agents
                .upgrade()
                .ok_or_else(|| anyhow::anyhow!("agent manager has stopped"))?,
        })
    }
}
#[derive(Clone)]
pub struct AgentHandle {
    inner: Arc<HandleInner>,
}
struct HandleInner {
    agent: AutonomousAgent,
    index: std::sync::Weak<Mutex<HashMap<String, AgentHandle>>>,
    alive: AtomicBool,
    stopping: AtomicBool,
    stopped: watch::Sender<bool>,
    drop_callback: parking_lot::Mutex<Option<Box<dyn FnOnce() + Send + Sync + 'static>>>,
    shutdown: parking_lot::Mutex<Option<tokio::task::JoinHandle<()>>>,
}
impl Drop for HandleInner {
    fn drop(&mut self) {
        if let Some(callback) = self.drop_callback.get_mut().take() {
            callback();
        }
    }
}
impl AgentManager {
    pub(crate) fn runtime(&self) -> dolores_core::agent::AgentRuntime {
        self.runtime.clone()
    }
    pub(crate) fn remove_closed(&self, id: &str) {
        if let Some(handle) = self.agents.lock().unwrap().remove(id) {
            handle.inner.alive.store(false, Ordering::Release);
            handle.inner.stopped.send_replace(true);
        }
    }
    pub fn new() -> Self {
        Self::default()
    }
    pub fn downgrade(&self) -> WeakAgentManager {
        WeakAgentManager {
            agents: Arc::downgrade(&self.agents),
            runtime: self.runtime.reference(),
        }
    }
    pub fn spawn(
        &self,
        agent: AutonomousAgent,
        drop_callback: Option<Box<dyn FnOnce() + Send + Sync + 'static>>,
    ) -> Result<AgentHandle> {
        let id = agent.id().to_string();
        if id.trim().is_empty() {
            anyhow::bail!("agent id must not be empty");
        }
        let handle = AgentHandle {
            inner: Arc::new(HandleInner {
                agent,
                index: Arc::downgrade(&self.agents),
                alive: AtomicBool::new(true),
                stopping: AtomicBool::new(false),
                stopped: watch::channel(false).0,
                drop_callback: parking_lot::Mutex::new(drop_callback),
                shutdown: parking_lot::Mutex::new(None),
            }),
        };
        let mut agents = self.agents.lock().unwrap();
        if agents.contains_key(&id) {
            anyhow::bail!("agent {id} is already running or draining");
        }
        agents.insert(id, handle.clone());
        let mut activity = handle.runtime().subscribe_activity();
        let observed_id = handle.id().to_owned();
        let observed = Arc::downgrade(&handle.inner);
        // The receiver holds no Agent/manager reference. It exits when the
        // observed instance is released; execution never depends on observers.
        tokio::spawn(async move {
            loop {
                crate::events::notify::service_notify(
                    crate::events::notify::ServiceNotification::DataChanged(
                        crate::events::event::DataChangedEvent::AgentActivity {
                            session_id: observed_id.clone(),
                        },
                    ),
                );
                if observed.upgrade().is_none_or(|inner| {
                    !inner.alive.load(Ordering::Acquire) || inner.agent.runtime().is_closed()
                }) {
                    break;
                }
                if activity.changed().await.is_err() {
                    break;
                }
            }
        });
        Ok(handle)
    }
    pub fn get(&self, id: &str) -> Option<AgentHandle> {
        self.agents.lock().unwrap().get(id).cloned()
    }
    /// A product read snapshot, including child and idle instances. Do not hold
    /// the registry lock while querying journals or awaiting a response.
    pub fn live_agents(&self) -> Vec<AgentHandle> {
        self.agents
            .lock()
            .unwrap()
            .values()
            .filter(|agent| agent.alive())
            .cloned()
            .collect()
    }
    pub async fn stop(&self, id: &str) -> Result<()> {
        self.get(id)
            .ok_or_else(|| anyhow::anyhow!("agent {id} is not running"))?
            .stop()
            .await
    }
    pub async fn stop_all(&self) -> Vec<String> {
        self.stop_all_until(tokio::time::Instant::now() + std::time::Duration::from_secs(5))
            .await
    }
    pub async fn stop_all_until(&self, deadline: tokio::time::Instant) -> Vec<String> {
        let handles = self
            .agents
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect::<Vec<_>>();
        futures_util::future::join_all(
            handles
                .into_iter()
                .map(|h| async move { h.stop_until(deadline).await.err().map(|e| e.to_string()) }),
        )
        .await
        .into_iter()
        .flatten()
        .collect()
    }
}
impl AgentHandle {
    pub fn id(&self) -> &str {
        self.inner.agent.id()
    }
    pub fn alive(&self) -> bool {
        self.inner.alive.load(Ordering::Acquire) && !self.inner.agent.runtime().is_closed()
    }
    pub fn runtime(&self) -> &dolores_core::agent::AgentHandle {
        self.inner.agent.runtime()
    }
    pub fn scope(&self) -> &Arc<crate::tools::Scope> {
        self.inner.agent.scope()
    }
    pub async fn input_receipt(&self, command_key: &str) -> Result<Option<InputReceipt>> {
        Ok(self
            .inner
            .agent
            .runtime()
            .input_receipt(command_key)
            .await?)
    }
    pub fn current_run(&self) -> Option<RunHandle> {
        self.inner.agent.runtime().current_run()
    }
    pub fn run(&self, run_id: &str) -> Option<RunHandle> {
        self.inner.agent.runtime().run(run_id)
    }
    pub async fn send_input(&self, input: Vec<UserContent>) -> Result<InputReceipt> {
        self.submit(InputSubmission::new(input), None).await
    }
    pub async fn submit(
        &self,
        input: InputSubmission,
        target: Option<&str>,
    ) -> Result<InputReceipt> {
        if let Some(receipt) = self.input_receipt(&input.command_key).await? {
            if receipt.fingerprint != input.fingerprint()
                || target.is_some_and(|run| run != receipt.run_id)
            {
                anyhow::bail!(
                    "command_conflict: input key was used with a different payload or run"
                );
            }
            return Ok(receipt);
        }
        if !self.alive() || self.inner.stopping.load(Ordering::Acquire) {
            anyhow::bail!("agent admission is closed");
        }
        if let Some(run_id) = target {
            let run = self
                .run(run_id)
                .ok_or_else(|| anyhow::anyhow!("run {run_id} does not exist"))?;
            return Ok(run.steer(input).await?);
        }
        if let Some(run) = self.current_run() {
            if !matches!(run.snapshot().state, RunState::Finished { .. }) {
                return Ok(run.steer(input).await?);
            }
        }
        let run_id = dolores_core::agent::new_id();
        let (_, receipt) = self
            .inner
            .agent
            .runtime()
            .start_with_id(run_id, input, RunLimits::default())
            .await?;
        Ok(receipt)
    }
    pub async fn send_input_and_wait(&self, input: Vec<UserContent>) -> Result<AgentRunResult> {
        let receipt = self.send_input(input).await?;
        let run = self
            .run(&receipt.run_id)
            .ok_or_else(|| anyhow::anyhow!("accepted run is unavailable"))?;
        Ok(super::execution::outcome_result(run.wait().await?)?)
    }
    pub fn interrupt_run(&self, id: &str) -> Result<StopReceipt> {
        let receipt = self
            .run(id)
            .ok_or_else(|| anyhow::anyhow!("run {id} is not available"))?
            .request_stop(StopReason::User);
        if matches!(
            receipt,
            StopReceipt::AcceptedLocal | StopReceipt::AlreadyStopping
        ) {
            crate::events::notify::service_notify(
                crate::events::notify::ServiceNotification::agent_run_state(
                    self.id(),
                    id,
                    crate::agent::AgentRunState::Stopping,
                ),
            );
        }
        Ok(receipt)
    }
    pub async fn interrupt(&self) -> Result<()> {
        if let Some(run) = self.current_run() {
            self.interrupt_run(run.id())?;
        }
        Ok(())
    }
    pub async fn stop(&self) -> Result<()> {
        self.stop_until(tokio::time::Instant::now() + std::time::Duration::from_secs(5))
            .await
    }
    pub async fn stop_until(&self, deadline: tokio::time::Instant) -> Result<()> {
        if !self.inner.stopping.swap(true, Ordering::AcqRel) {
            let inner = self.inner.clone();
            if let Some(run) = self.current_run() {
                run.request_stop(StopReason::Shutdown);
            }
            let join = tokio::spawn(async move {
                loop {
                    let report = inner
                        .agent
                        .runtime()
                        .shutdown_until(
                            tokio::time::Instant::now() + std::time::Duration::from_secs(5),
                        )
                        .await;
                    if report.complete {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
                inner.alive.store(false, Ordering::Release);
                if let Some(index) = inner.index.upgrade() {
                    index.lock().unwrap().remove(inner.agent.id());
                }
                inner.stopped.send_replace(true);
                if let Some(callback) = inner.drop_callback.lock().take() {
                    callback();
                }
            });
            *self.inner.shutdown.lock() = Some(join);
        }
        let mut stopped = self.inner.stopped.subscribe();
        tokio::time::timeout_at(deadline, async {
            loop {
                if *stopped.borrow() {
                    return Ok(());
                }
                stopped
                    .changed()
                    .await
                    .map_err(|_| anyhow::anyhow!("shutdown observer closed"))?;
            }
        })
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "agent {} is still draining; runtime remains indexed",
                self.id()
            )
        })?
    }
    pub async fn set_model(&self, model: RigCompletionModel, profile: ModelProfile) -> Result<()> {
        self.inner.agent.set_model(model, profile);
        Ok(())
    }
    pub async fn reload_context(&self) -> Result<()> {
        self.inner.agent.reload_context().await
    }
}
