use crate::agent::{
    AgentHandle, InputReceipt, RecordedMessage, Result, RootBindings, RunOutcome, RunState,
    WorkContext,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ControlEvent {
    ScopeOpened {
        root_agent: String,
    },
    AgentReserved {
        agent_id: String,
        parent_id: String,
        title: String,
        task: String,
    },
    AgentOpened {
        agent_id: String,
    },
    AgentClosing {
        agent_id: String,
    },
    AgentClosed {
        agent_id: String,
    },
    RunReserved {
        agent_id: String,
        run_id: String,
    },
    RunBound {
        agent_id: String,
        run_id: String,
    },
    RunAbandoned {
        agent_id: String,
        run_id: String,
        reason: String,
    },
    RunNoticeSettled {
        agent_id: String,
        run_id: String,
        message_id: String,
        receipt: Option<InputReceipt>,
        error: Option<String>,
    },
    DeliveryPrepared {
        message_id: String,
        target_agent: String,
        requested_run: Option<String>,
        input: super::super::InputSubmission,
    },
    DeliverySettled {
        message_id: String,
        receipt: Option<InputReceipt>,
        error: Option<String>,
    },
    ScopeSealing {
        reason: String,
    },
    ScopeClosed,
}

/// Stable protocol identities allow acceptance to be resolved after process
/// loss. Knowing an identity grants no runtime authority.
pub fn control_id(scope: &str, kind: &str, key: &str) -> String {
    uuid::Uuid::new_v5(
        &uuid::Uuid::NAMESPACE_URL,
        format!("dolores:{scope}:{kind}:{key}").as_bytes(),
    )
    .to_string()
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentLifecycle {
    Opening,
    Open,
    Closing,
    Closed,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskSummary {
    pub origin: String,
    pub message_id: String,
    pub summary: String,
    pub truncated: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSummary {
    pub id: String,
    pub parent_id: Option<String>,
    pub title: String,
    pub task: Option<TaskSummary>,
    pub lifecycle: AgentLifecycle,
    pub activity: String,
    pub current_run_id: Option<String>,
    pub can_send: bool,
    pub can_wait: bool,
    pub can_close: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentPage {
    pub scope_id: String,
    pub self_id: String,
    pub revision: u64,
    pub agents: Vec<AgentSummary>,
    pub next_cursor: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpawnRequest {
    pub task: String,
    pub title: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpawnReceipt {
    pub scope_id: String,
    pub agent_id: String,
    pub run_id: String,
    pub input: InputReceipt,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendRequest {
    pub agent_id: String,
    pub message: String,
    pub run_id: Option<String>,
    pub in_reply_to: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendReceipt {
    pub message_id: String,
    pub target_agent_id: String,
    pub input: InputReceipt,
}
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitUntil {
    #[default]
    RunFinished,
    Closed,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WaitRequest {
    #[serde(default)]
    pub agent_ids: Vec<String>,
    #[serde(default)]
    pub run_ids: Vec<String>,
    #[serde(default)]
    pub until: WaitUntil,
    pub timeout_ms: Option<u64>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentResult {
    pub agent_id: String,
    pub outcome: RunOutcome,
    pub messages: Vec<RecordedMessage>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaitResult {
    pub reason: String,
    pub results: Vec<AgentResult>,
    pub agents: Vec<AgentSummary>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloseReceipt {
    pub agent_id: String,
    pub lifecycle: AgentLifecycle,
}

/// Factory assembles a host session and ports. Only Runtime opens controllers.
#[async_trait::async_trait]
pub trait ChildFactory: Send + Sync {
    async fn prepare(
        &self,
        child_id: &str,
        caller: &WorkContext,
        request: &SpawnRequest,
    ) -> Result<RootBindings>;
    async fn opened(&self, _agent: AgentHandle) -> Result<()> {
        Ok(())
    }
    async fn closed(&self, _agent_id: &str) -> Result<()> {
        Ok(())
    }
    async fn abandon(&self, _agent_id: &str) -> Result<()> {
        Ok(())
    }
}
#[derive(Clone)]
pub struct CooperationBindings {
    pub title: String,
    pub max_agents: usize,
    pub max_runs: usize,
    pub max_work: usize,
    pub max_messages: usize,
    pub max_depth: usize,
    pub max_duration: Option<std::time::Duration>,
}
impl Default for CooperationBindings {
    fn default() -> Self {
        Self {
            title: String::new(),
            max_agents: 8,
            max_runs: 256,
            max_work: 8192,
            max_messages: 4096,
            max_depth: 3,
            max_duration: None,
        }
    }
}

#[async_trait::async_trait]
pub trait AgentControl: Send + Sync {
    async fn list(
        &self,
        caller: &WorkContext,
        include_closed: bool,
        cursor: Option<&str>,
    ) -> Result<AgentPage>;
    async fn spawn(
        &self,
        caller: &WorkContext,
        request: SpawnRequest,
        factory: Arc<dyn ChildFactory>,
    ) -> Result<SpawnReceipt>;
    async fn send(&self, caller: &WorkContext, request: SendRequest) -> Result<SendReceipt>;
    async fn wait(&self, caller: &WorkContext, request: WaitRequest) -> Result<WaitResult>;
    async fn close(&self, caller: &WorkContext, agent_id: &str) -> Result<CloseReceipt>;
}

pub fn activity(state: Option<RunState>, lifecycle: AgentLifecycle) -> String {
    if lifecycle != AgentLifecycle::Open {
        return format!("{lifecycle:?}").to_lowercase();
    }
    match state {
        None | Some(RunState::Finished { .. }) => "idle".into(),
        Some(RunState::Queued) => "queued".into(),
        Some(RunState::Draining { .. }) => "draining".into(),
        Some(RunState::Active { stage }) => serde_json::to_value(stage)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "active".into()),
    }
}
