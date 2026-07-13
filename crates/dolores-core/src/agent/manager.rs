use crate::Result;
use crate::agent::cache::StreamCache;
use crate::agent::error::AgentRunError;
use crate::agent::{AgentRunResult, AutonomousAgent};
use crate::model::{ModelProfile, RigCompletionModel};
use crate::service::notify::ServiceNotification;
use crate::sync::mailbox::{MailboxReader, MailboxWriter};
use rig_core::message::UserContent;
use scopeguard::guard;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::{Mutex as TokioMutex, oneshot};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

const MANAGED_AGENT_MAX_TURNS: usize = usize::MAX;

#[derive(Clone, Default)]
pub(crate) struct AgentManager {
    agents: Arc<Mutex<HashMap<String, AgentHandle>>>,
}

pub enum AgentCommand {
    Interrupt(oneshot::Sender<Result<()>>),
    Stop(oneshot::Sender<Result<()>>),
    SetModel {
        model: RigCompletionModel,
        profile: ModelProfile,
    },
}

pub struct AgentRunRequest {
    pub input: Vec<UserContent>,
    pub reply: oneshot::Sender<Result<AgentRunResult>>,
}

#[derive(Clone)]
pub(crate) struct AgentHandle {
    id: String,
    stream_cache: Arc<StreamCache>,
    tx_run: MailboxWriter<AgentRunRequest>,
    tx_ctrl: MailboxWriter<AgentCommand>,
    join: Arc<TokioMutex<Option<JoinHandle<()>>>>,
}

#[derive(Default)]
struct AgentState {
    stop_requested: CancellationToken,
}
impl AgentManager {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn spawn(&self, agent: AutonomousAgent) -> Result<AgentHandle> {
        let id = agent.id().to_string();
        if id.trim().is_empty() {
            return Err(anyhow::anyhow!("agent id must not be empty"));
        }
        let stream_cache = agent.clone_stream_cache();
        let (tx_run, rx_run) = crate::sync::mailbox::mailbox();
        let (tx, rx) = crate::sync::mailbox::mailbox();
        let state = Arc::new(AgentState::default());
        let join = spawn_agent_actor(
            id.clone(),
            agent,
            tx_run.clone(),
            rx_run,
            rx,
            state.clone(),
            self.agents.clone(),
        );
        let handle = AgentHandle {
            id: id.clone(),
            stream_cache,
            tx_run,
            tx_ctrl: tx,
            join: Arc::new(TokioMutex::new(Some(join))),
        };
        self.insert_handle(id, handle.clone())?;
        Ok(handle)
    }

    pub(crate) fn get(&self, id: &str) -> Option<AgentHandle> {
        self.agents
            .lock()
            .expect("agent manager mutex poisoned")
            .get(id)
            .cloned()
    }
    #[allow(unused)]
    pub(crate) async fn stop(&self, id: &str) -> Result<()> {
        let handle = self
            .agents
            .lock()
            .expect("agent manager mutex poisoned")
            .remove(id)
            .ok_or_else(|| anyhow::anyhow!(format!("agent {id} is not running")))?;
        handle.stop().await
    }

    pub(crate) async fn stop_all(&self) {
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
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn stream_cache(&self) -> Arc<StreamCache> {
        self.stream_cache.clone()
    }

    pub(crate) fn try_send_input(&self, input: Vec<UserContent>) -> Result<(), Vec<UserContent>> {
        let (reply, _reply_rx) = oneshot::channel();
        match self.tx_run.try_send(AgentRunRequest { input, reply }) {
            Ok(_) => Ok(()),
            Err(e) => Err(e.input),
        }
    }

    pub(crate) async fn send_input_and_wait(
        &self,
        input: Vec<UserContent>,
    ) -> Result<AgentRunResult> {
        let (reply, reply_rx) = oneshot::channel();
        self.tx_run
            .try_send(AgentRunRequest { input, reply })
            .map_err(|_| anyhow::anyhow!(format!("agent {} is not running", self.id)))?;
        reply_rx
            .await
            .map_err(|_| anyhow::anyhow!(format!("agent {} reply channel closed", self.id)))?
    }

    pub(crate) async fn interrupt(&self) -> Result<()> {
        let (reply, rx) = oneshot::channel();
        self.tx_ctrl
            .try_send(AgentCommand::Interrupt(reply))
            .map_err(|_| anyhow::anyhow!(format!("agent {} is not running", self.id)))?;
        rx.await
            .map_err(|_| anyhow::anyhow!(format!("agent {} interrupt channel closed", self.id)))?
    }

    pub(crate) async fn stop(&self) -> Result<()> {
        let (reply, rx) = oneshot::channel();
        self.tx_ctrl
            .try_send(AgentCommand::Stop(reply))
            .map_err(|_| anyhow::anyhow!(format!("agent {} is not running", self.id)))?;
        let result = rx
            .await
            .map_err(|_| anyhow::anyhow!(format!("agent {} stop reply channel closed", self.id)))?;
        let join = self.join.lock().await.take();
        if let Some(join) = join {
            let _ = join.await;
        }
        result
    }

    pub(crate) async fn set_model(
        &self,
        model: RigCompletionModel,
        model_profile: ModelProfile,
    ) -> Result<()> {
        self.tx_ctrl
            .try_send(AgentCommand::SetModel {
                model,
                profile: model_profile,
            })
            .map_err(|_| anyhow::anyhow!(format!("agent {} is not running", self.id)))?;
        Ok(())
    }
}

fn spawn_agent_actor(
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
            while let Ok(mut req) = rx_run.recv().await {
                let req = req.take_inner();
                let res = agent
                    .run_with_stop(
                        req.input,
                        MANAGED_AGENT_MAX_TURNS,
                        Some(agent_state.stop_requested.clone()),
                        false,
                    )
                    .await;
                if let Err(e) = &res {
                    crate::service::notify::service_notify(ServiceNotification::agent_run_err(
                        agent.id(),
                        e.clone(),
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
                    state.stop_requested.cancel();
                    let _ = reply.send(Ok(()));
                }
                AgentCommand::Stop(reply) => {
                    state.stop_requested.cancel();
                    let _ = reply.send(Ok(()));
                    break;
                }
                AgentCommand::SetModel { model, profile } => {
                    agent.set_model(model, profile);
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
