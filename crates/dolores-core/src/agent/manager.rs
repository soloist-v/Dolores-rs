use crate::agent::{AgentRunResult, AutonomousAgent};
use crate::{Error, Result};
use rig_core::OneOrMany;
use rig_core::message::UserContent;
use scopeguard::guard;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::{mpsc, oneshot};

const AGENT_COMMAND_BUFFER: usize = 16;
const MANAGED_AGENT_MAX_TURNS: usize = usize::MAX;

#[derive(Clone, Default)]
pub struct AgentManager {
    agents: Arc<Mutex<HashMap<String, AgentHandle>>>,
}

pub enum AgentCommand {
    Run(AgentRunRequest),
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
        let stop_requested = Arc::new(AtomicBool::new(false));
        let handle = AgentHandle {
            id: id.clone(),
            tx,
            log_ref,
            stop_requested: stop_requested.clone(),
        };
        {
            let mut agents = self.agents.lock().expect("agent manager mutex poisoned");
            if agents.contains_key(&id) {
                return Err(Error::msg(format!("agent {id} is already running")));
            }
            agents.insert(id.clone(), handle.clone());
        }
        spawn_agent_actor(id, agent, rx, stop_requested, self.agents.clone());
        Ok(handle)
    }

    pub fn get(&self, id: &str) -> Option<AgentHandle> {
        self.agents
            .lock()
            .expect("agent manager mutex poisoned")
            .get(id)
            .cloned()
    }

    pub async fn stop_all(&self) {
        let handles = self
            .agents
            .lock()
            .expect("agent manager mutex poisoned")
            .values()
            .cloned()
            .collect::<Vec<_>>();
        for handle in handles {
            let _ = handle.stop().await;
        }
    }
}

impl AgentHandle {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn log_ref(&self) -> &AgentLogRef {
        &self.log_ref
    }

    pub async fn send(&self, input: OneOrMany<UserContent>) -> Result<AgentRunResult> {
        self.stop_requested.store(false, Ordering::Release);
        let (reply, rx) = oneshot::channel();
        let send_result = self
            .tx
            .send(AgentCommand::Run(AgentRunRequest { input, reply }))
            .await;
        if send_result.is_err() {
            return Err(Error::msg(format!("agent {} is not running", self.id)));
        }
        let result = rx
            .await
            .map_err(|_| Error::msg(format!("agent {} reply channel closed", self.id)))?;
        result
    }

    pub async fn stop(&self) -> Result<()> {
        self.stop_requested.store(true, Ordering::Release);
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(AgentCommand::Stop(reply))
            .await
            .map_err(|_| Error::msg(format!("agent {} is not running", self.id)))?;
        rx.await
            .map_err(|_| Error::msg(format!("agent {} stop reply channel closed", self.id)))?
    }
}

fn spawn_agent_actor(
    id: String,
    mut agent: AutonomousAgent,
    mut rx: mpsc::Receiver<AgentCommand>,
    stop_requested: Arc<AtomicBool>,
    agents: Arc<Mutex<HashMap<String, AgentHandle>>>,
) {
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
                    let result = agent
                        .run_with_stop(
                            request.input,
                            MANAGED_AGENT_MAX_TURNS,
                            Some(stop_requested.clone()),
                        )
                        .await;
                    let _ = request.reply.send(result);
                }
                AgentCommand::Stop(reply) => {
                    let _ = reply.send(Ok(()));
                    break;
                }
            }
        }
        drop(cleanup);
    });
}
