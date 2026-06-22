use crate::agent::{AgentRunResult, AutonomousAgent};
use crate::{Error, Result};
use rig_core::message::UserContent;
use rig_core::OneOrMany;
use scopeguard::guard;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering}, Arc,
    Mutex,
};
use tokio::sync::{mpsc, oneshot, Mutex as TokioMutex};
use tokio::task::JoinHandle;

const AGENT_COMMAND_BUFFER: usize = 16;
const MANAGED_AGENT_MAX_TURNS: usize = usize::MAX;

#[derive(Clone, Default)]
pub struct AgentManager {
    agents: Arc<Mutex<HashMap<String, AgentHandle>>>,
}

pub enum AgentCommand {
    Run(AgentRunRequest),
    Interrupt(oneshot::Sender<Result<()>>),
    Stop(oneshot::Sender<Result<()>>),
}

pub struct AgentRunRequest {
    pub input: OneOrMany<UserContent>,
    pub reply: oneshot::Sender<Result<AgentRunResult>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentLogRef {
    pub id: String,
    pub session_db_path: PathBuf,
    pub conversation_path: PathBuf,
}

#[derive(Clone)]
pub struct AgentHandle {
    id: String,
    tx: mpsc::Sender<AgentCommand>,
    log_ref: AgentLogRef,
    join: Arc<TokioMutex<Option<JoinHandle<()>>>>,
}

#[derive(Default)]
struct AgentState {
    stop_requested: Arc<AtomicBool>,
}
impl AgentManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn spawn(&self, agent: AutonomousAgent) -> Result<AgentHandle> {
        let id = agent.id().to_string();
        if id.trim().is_empty() {
            return Err(Error::msg("agent id must not be empty"));
        }
        let log_ref = agent.log_ref();
        let (tx, rx) = mpsc::channel(AGENT_COMMAND_BUFFER);
        let state = Arc::new(AgentState::default());
        let join = spawn_agent_actor(id.clone(), agent, rx, state.clone(), self.agents.clone());
        let handle = AgentHandle {
            id: id.clone(),
            tx,
            log_ref,
            join: Arc::new(TokioMutex::new(Some(join))),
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

    pub fn handles(&self) -> Vec<AgentHandle> {
        self.agents
            .lock()
            .expect("agent manager mutex poisoned")
            .values()
            .cloned()
            .collect()
    }

    pub async fn stop(&self, id: &str) -> Result<()> {
        let handle = self
            .agents
            .lock()
            .expect("agent manager mutex poisoned")
            .remove(id)
            .ok_or_else(|| Error::msg(format!("agent {id} is not running")))?;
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
            return Err(Error::msg(format!("agent {id} is already running")));
        }
        agents.insert(id, handle);
        Ok(())
    }
}

impl AgentHandle {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn log_ref(&self) -> &AgentLogRef {
        &self.log_ref
    }

    pub async fn send_input(&self, input: OneOrMany<UserContent>) -> Result<()> {
        let (reply, _reply_rx) = oneshot::channel();
        self.tx
            .send(AgentCommand::Run(AgentRunRequest { input, reply }))
            .await
            .map_err(|_| Error::msg(format!("agent {} is not running", self.id)))?;
        Ok(())
    }

    pub async fn send_input_and_wait(
        &self,
        input: OneOrMany<UserContent>,
    ) -> Result<AgentRunResult> {
        let (reply, reply_rx) = oneshot::channel();
        self.tx
            .send(AgentCommand::Run(AgentRunRequest { input, reply }))
            .await
            .map_err(|_| Error::msg(format!("agent {} is not running", self.id)))?;
        reply_rx
            .await
            .map_err(|_| Error::msg(format!("agent {} reply channel closed", self.id)))?
    }

    pub async fn interrupt(&self) -> Result<()> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(AgentCommand::Interrupt(reply))
            .await
            .map_err(|_| Error::msg(format!("agent {} is not running", self.id)))?;
        rx.await
            .map_err(|_| Error::msg(format!("agent {} interrupt channel closed", self.id)))?
    }

    pub async fn stop(&self) -> Result<()> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(AgentCommand::Stop(reply))
            .await
            .map_err(|_| Error::msg(format!("agent {} is not running", self.id)))?;
        let result = rx
            .await
            .map_err(|_| Error::msg(format!("agent {} stop reply channel closed", self.id)))?;
        let join = self.join.lock().await.take();
        if let Some(join) = join {
            let _ = join.await;
        }
        result
    }
}

fn spawn_agent_actor(
    id: String,
    mut agent: AutonomousAgent,
    mut rx: mpsc::Receiver<AgentCommand>,
    state: Arc<AgentState>,
    agents: Arc<Mutex<HashMap<String, AgentHandle>>>,
) -> JoinHandle<()> {
    let (agent_run_tx, mut agent_run_rx) = mpsc::channel::<AgentRunRequest>(1);
    let agent_state = Arc::clone(&state);
    let handle = tokio::spawn(async move {
        while let Some(req) = agent_run_rx.recv().await {
            agent_state.stop_requested.store(false, Ordering::Release);
            let res = agent
                .run_with_stop(
                    req.input,
                    MANAGED_AGENT_MAX_TURNS,
                    Some(agent_state.stop_requested.clone()),
                )
                .await;
            let _ = req.reply.send(res);
        }
    });
    tokio::spawn(async move {
        let cleanup = guard(id.clone(), |id| {
            agents
                .lock()
                .expect("agent manager mutex poisoned")
                .remove(&id);
        });
        while let Some(command) = rx.recv().await {
            match command {
                AgentCommand::Run(request) => {
                    if let Err(e) = agent_run_tx.try_send(request) {
                        let _ = e
                            .into_inner()
                            .reply
                            .send(Err(Error::msg("agent is busy running another input")));
                    }
                }
                AgentCommand::Interrupt(reply) => {
                    state.stop_requested.store(true, Ordering::Release);
                    let _ = reply.send(Ok(()));
                }
                AgentCommand::Stop(reply) => {
                    state.stop_requested.store(true, Ordering::Release);
                    let _ = reply.send(Ok(()));
                    break;
                }
            }
        }
        handle.abort();
        let _ = handle.await;
        drop(agent_run_tx);
        drop(cleanup);
    })
}
