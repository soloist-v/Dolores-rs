use crate::Result;
use crate::agent::cache::StreamCache;
use crate::agent::{AgentRunResult, AgentRunState, AutonomousAgent};
use crate::model::{ModelProfile, RigCompletionModel};
use crate::service::notify::ServiceNotification;
use crate::sync::mailbox::{MailboxReader, MailboxWriter};
use rig_core::message::UserContent;
use scopeguard::guard;
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

const MANAGED_AGENT_MAX_TURNS: usize = usize::MAX;

#[derive(Clone, Default)]
pub struct AgentManager {
    agents: Arc<Mutex<HashMap<String, AgentHandle>>>,
}

pub enum AgentCommand {
    Interrupt(oneshot::Sender<Result<()>>),
    Stop(oneshot::Sender<Result<()>>),
    SetModel {
        model: RigCompletionModel,
        profile: ModelProfile,
        reply: oneshot::Sender<Result<()>>,
    },
    ReloadContext(oneshot::Sender<Result<()>>),
}

pub struct AgentRunRequest {
    pub input: Vec<UserContent>,
    pub reply: oneshot::Sender<Result<AgentRunResult>>,
}

#[derive(Clone)]
pub struct AgentHandle {
    inner: Arc<HandlerInner>,
}

struct HandlerInner {
    id: String,
    drop_callback: Option<Box<dyn FnOnce() + Send + Sync + 'static>>,
    stream_cache: Arc<StreamCache>,
    tx_run: MailboxWriter<AgentRunRequest>,
    tx_ctrl: MailboxWriter<AgentCommand>,
    join: parking_lot::Mutex<Option<JoinHandle<()>>>,
    alive: Arc<AtomicBool>,
}

impl Drop for HandlerInner {
    fn drop(&mut self) {
        self.alive
            .store(false, std::sync::atomic::Ordering::Relaxed);
        if let Some(callback) = self.drop_callback.take() {
            callback();
        }
    }
}

#[derive(Default)]
struct AgentState {
    run_cancellation: parking_lot::Mutex<CancellationToken>,
}

impl AgentState {
    fn run_cancellation_token(&self) -> CancellationToken {
        self.run_cancellation.lock().clone()
    }

    /// Cancel the active run and prepare an independent token for the next
    /// run. `CancellationToken` cannot be reset after cancellation, so
    /// reusing it would make every resumed run stop immediately.
    fn interrupt_run(&self) {
        let mut token = self.run_cancellation.lock();
        token.cancel();
        *token = CancellationToken::new();
    }

    fn stop(&self) {
        self.run_cancellation.lock().cancel();
    }
}
impl AgentManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn spawn(
        &self,
        agent: AutonomousAgent,
        drop_callback: Option<Box<dyn FnOnce() + Send + Sync + 'static>>,
    ) -> Result<AgentHandle> {
        let id = agent.id().to_string();
        if id.trim().is_empty() {
            return Err(anyhow::anyhow!("agent id must not be empty"));
        }
        let stream_cache = agent.clone_stream_cache();
        let (tx_run, rx_run) = crate::sync::mailbox::mailbox();
        let (tx, rx) = crate::sync::mailbox::mailbox();
        let state = Arc::new(AgentState::default());
        let alive = Arc::new(AtomicBool::new(true));
        let join = spawn_agent_actor(
            alive.clone(),
            id.clone(),
            agent,
            tx_run.clone(),
            rx_run,
            rx,
            state.clone(),
            self.agents.clone(),
        );
        let handle = AgentHandle {
            inner: Arc::new(HandlerInner {
                id: id.clone(),
                drop_callback,
                stream_cache,
                tx_run,
                tx_ctrl: tx,
                join: parking_lot::Mutex::new(Some(join)),
                alive,
            }),
        };
        self.insert_handle(id, handle.clone())?;
        Ok(handle)
    }

    pub fn get(&self, id: &str) -> Option<AgentHandle> {
        self.agents
            .lock()
            .expect("agent manager mutex poisoned")
            .get(id)
            .cloned()
    }
    #[allow(unused)]
    pub async fn stop(&self, id: &str) -> Result<()> {
        let handle = self
            .agents
            .lock()
            .expect("agent manager mutex poisoned")
            .remove(id)
            .ok_or_else(|| anyhow::anyhow!(format!("agent {id} is not running")))?;
        handle.stop().await
    }

    pub async fn stop_all(&self) {
        let handles = {
            let mut agents = self.agents.lock().expect("agent manager mutex poisoned");
            agents.drain().map(|(_, handle)| handle).collect::<Vec<_>>()
        };
        for handle in handles {
            let _ = handle.stop().await;
        }
    }

    fn insert_handle(&self, id: String, handle: AgentHandle) -> Result<()> {
        let mut agents = self.agents.lock().expect("agent manager mutex poisoned");
        if agents.contains_key(&id) {
            return Err(anyhow::anyhow!(format!("agent {id} is already running")));
        }
        agents.insert(id, handle);
        Ok(())
    }
}

impl AgentHandle {
    #[allow(unused)]
    pub fn id(&self) -> &str {
        &self.inner.id
    }

    pub fn alive(&self) -> bool {
        self.inner.alive.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn stream_cache(&self) -> Arc<StreamCache> {
        self.inner.stream_cache.clone()
    }

    pub fn try_send_input(&self, input: Vec<UserContent>) -> Result<(), Vec<UserContent>> {
        let (reply, _reply_rx) = oneshot::channel();
        match self.inner.tx_run.try_send(AgentRunRequest { input, reply }) {
            Ok(_) => Ok(()),
            Err(e) => Err(e.input),
        }
    }

    pub async fn send_input_and_wait(&self, input: Vec<UserContent>) -> Result<AgentRunResult> {
        let (reply, reply_rx) = oneshot::channel();
        self.inner
            .tx_run
            .try_send(AgentRunRequest { input, reply })
            .map_err(|_| anyhow::anyhow!(format!("agent {} is not running", self.inner.id)))?;
        reply_rx
            .await
            .map_err(|_| anyhow::anyhow!(format!("agent {} reply channel closed", self.inner.id)))?
    }

    pub async fn interrupt(&self) -> Result<()> {
        let (reply, rx) = oneshot::channel();
        self.inner
            .tx_ctrl
            .try_send(AgentCommand::Interrupt(reply))
            .map_err(|_| anyhow::anyhow!(format!("agent {} is not running", self.inner.id)))?;
        rx.await.map_err(|_| {
            anyhow::anyhow!(format!("agent {} interrupt channel closed", self.inner.id))
        })?
    }

    pub async fn stop(&self) -> Result<()> {
        let (reply, rx) = oneshot::channel();
        self.inner
            .tx_ctrl
            .try_send(AgentCommand::Stop(reply))
            .map_err(|_| anyhow::anyhow!(format!("agent {} is not running", self.inner.id)))?;
        let result = rx.await.map_err(|_| {
            anyhow::anyhow!(format!("agent {} stop reply channel closed", self.inner.id))
        })?;
        let join = self.inner.join.lock().take();
        if let Some(join) = join {
            let _ = join.await;
        }
        result
    }

    pub async fn set_model(
        &self,
        model: RigCompletionModel,
        model_profile: ModelProfile,
    ) -> Result<()> {
        let (reply, rx) = oneshot::channel();
        self.inner
            .tx_ctrl
            .try_send(AgentCommand::SetModel {
                model,
                profile: model_profile,
                reply,
            })
            .map_err(|_| anyhow::anyhow!(format!("agent {} is not running", self.inner.id)))?;
        rx.await.map_err(|_| {
            anyhow::anyhow!(format!(
                "agent {} reload context channel closed",
                self.inner.id
            ))
        })?
    }
    pub async fn reload_context(&self) -> Result<()> {
        let (reply, rx) = oneshot::channel();
        self.inner
            .tx_ctrl
            .try_send(AgentCommand::ReloadContext(reply))
            .map_err(|_| anyhow::anyhow!(format!("agent {} is not running", self.inner.id)))?;
        rx.await.map_err(|_| {
            anyhow::anyhow!(format!(
                "agent {} reload context channel closed",
                self.inner.id
            ))
        })?
    }
}

fn spawn_agent_actor(
    alive: Arc<AtomicBool>,
    id: String,
    agent: AutonomousAgent,
    tx_run: MailboxWriter<AgentRunRequest>,
    rx_run: MailboxReader<AgentRunRequest>,
    rx: MailboxReader<AgentCommand>,
    state: Arc<AgentState>,
    agents: Arc<Mutex<HashMap<String, AgentHandle>>>,
) -> JoinHandle<()> {
    let agent_state = Arc::clone(&state);
    let handle = tokio::spawn({
        let agent = agent.clone();
        async move {
            let _g = guard(alive, |alive| {
                alive.store(false, std::sync::atomic::Ordering::SeqCst);
            });
            while let Ok(mut req) = rx_run.recv().await {
                let req = req.take_inner();
                let run_id = uuid::Uuid::new_v4().simple().to_string();
                crate::service::notify::service_notify(ServiceNotification::agent_run_state(
                    agent.id(),
                    run_id.as_str(),
                    AgentRunState::Running,
                ));
                let res = agent
                    .run_with_stop(
                        req.input,
                        MANAGED_AGENT_MAX_TURNS,
                        Some(agent_state.run_cancellation_token()),
                        false,
                        run_id.clone(),
                    )
                    .await;
                if let Err(e) = &res {
                    crate::service::notify::service_notify(ServiceNotification::agent_run_err(
                        agent.id(),
                        e.clone(),
                    ));
                    crate::service::notify::service_notify(ServiceNotification::agent_run_state(
                        agent.id(),
                        run_id.as_str(),
                        AgentRunState::Failed,
                    ));
                } else {
                    crate::service::notify::service_notify(ServiceNotification::agent_run_state(
                        agent.id(),
                        run_id.as_str(),
                        AgentRunState::Completed,
                    ));
                }
                let _ = req.reply.send(res.map_err(|e| e.into()));
            }
        }
    });
    tokio::spawn(async move {
        let cleanup = guard(id.clone(), |id| {
            agents
                .lock()
                .expect("agent manager mutex poisoned")
                .remove(&id);
        });
        while let Ok(mut cmd) = rx.recv().await {
            let cmd = cmd.take_inner();
            match cmd {
                AgentCommand::Interrupt(reply) => {
                    state.interrupt_run();
                    let _ = reply.send(Ok(()));
                }
                AgentCommand::Stop(reply) => {
                    state.stop();
                    let _ = reply.send(Ok(()));
                    break;
                }
                AgentCommand::SetModel {
                    model,
                    profile,
                    reply,
                } => {
                    agent.set_model(model, profile);
                    let _ = reply.send(Ok(()));
                }
                AgentCommand::ReloadContext(reply) => {
                    let res = agent.reload_context().await;
                    let _ = reply.send(res);
                }
            }
        }
        tx_run.close();
        handle.abort();
        let _ = handle.await;
        drop(cleanup);
        crate::info!("agent: {} stopped", id);
    })
}

#[cfg(test)]
mod tests {
    use super::AgentState;

    #[test]
    fn interrupt_cancels_only_the_active_run() {
        let state = AgentState::default();
        let active_run = state.run_cancellation_token();

        state.interrupt_run();

        assert!(active_run.is_cancelled());
        assert!(!state.run_cancellation_token().is_cancelled());
    }
}
