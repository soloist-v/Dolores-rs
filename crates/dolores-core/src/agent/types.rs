use super::ModelObservation;
use rig_core::message::{Message, UserContent};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub type RunId = String;
pub type InputId = String;

/// A call occurrence in an immutable message; never a provider's reusable wire ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallRef {
    pub message_id: String,
    pub content_index: usize,
}

pub fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

#[derive(Debug, Clone, thiserror::Error, Serialize, Deserialize)]
#[error("{kind}: {message}")]
pub struct RuntimeError {
    pub kind: String,
    pub message: String,
    #[serde(default)]
    pub retryable: bool,
    #[serde(default)]
    pub observations: Vec<RecordedMessage>,
    #[serde(default)]
    pub unknown_effects: Vec<String>,
}

impl RuntimeError {
    pub fn new(kind: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            message: message.into(),
            retryable: false,
            observations: vec![],
            unknown_effects: vec![],
        }
    }
    pub fn cancelled() -> Self {
        Self::new("cancelled", "work cancelled")
    }
}
pub type Result<T> = std::result::Result<T, RuntimeError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordedMessage {
    /// Stable observation identity, independent of provider IDs and log position.
    #[serde(default = "new_id")]
    pub id: String,
    pub message: Message,
    #[serde(default)]
    pub metadata: Value,
    #[serde(default)]
    pub synthetic_by: Option<String>,
    #[serde(default)]
    pub final_response: bool,
}
impl From<Message> for RecordedMessage {
    fn from(message: Message) -> Self {
        Self {
            id: new_id(),
            message,
            metadata: Value::Null,
            synthetic_by: None,
            final_response: false,
        }
    }
}
impl RecordedMessage {
    pub(super) fn stamp_work(&mut self, id: &str) {
        if !self.metadata.is_object() {
            self.metadata = serde_json::json!({});
        }
        self.metadata["runtime_work_id"] = serde_json::json!(id);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InputOrigin {
    #[default]
    User,
    Delegation {
        parent_agent: String,
        scope_id: String,
    },
    Agent {
        sender_agent: String,
        sender_run: String,
        sender_work: String,
        scope_id: String,
        in_reply_to: Option<String>,
    },
    RuntimeNotice {
        child_agent: String,
        child_run: String,
        scope_id: String,
    },
}
impl InputOrigin {
    pub fn is_notice(&self) -> bool {
        matches!(self, Self::RuntimeNotice { .. })
    }
    pub fn is_user(&self) -> bool {
        matches!(self, Self::User)
    }
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputEffect {
    #[default]
    Steer,
    Cooperate,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputSourceFile {
    pub media_type: String,
    #[serde(with = "source_bytes")]
    pub data: Vec<u8>,
}

/// Host-owned, versioned evidence of the original input. The kernel preserves
/// this value without interpreting its resource or product semantics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputSource {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<InputSourceFile>,
    pub format: String,
    pub version: u32,
    pub value: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputSubmission {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<InputSource>,
    /// Stable across retries, including an HTTP request whose reply was lost.
    pub command_key: String,
    pub content: Vec<UserContent>,
    #[serde(default)]
    pub origin: InputOrigin,
    #[serde(default)]
    pub effect: InputEffect,
}
impl InputSubmission {
    pub fn new(content: Vec<UserContent>) -> Self {
        Self {
            source: None,
            command_key: new_id(),
            content,
            origin: InputOrigin::User,
            effect: InputEffect::Steer,
        }
    }
    pub fn fingerprint(&self) -> String {
        use sha2::{Digest, Sha256};
        let bytes = if self.source.is_some() {
            serde_json::to_vec(&(&self.content, &self.origin, self.effect, &self.source))
        } else if self.origin.is_user() && self.effect == InputEffect::Steer {
            serde_json::to_vec(&self.content)
        } else {
            serde_json::to_vec(&(&self.content, &self.origin, self.effect))
        }
        .expect("SDK content serializes");
        Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputReceipt {
    pub input_id: InputId,
    pub run_id: RunId,
    pub command_key: String,
    pub fingerprint: String,
    pub sequence: u64,
    #[serde(default)]
    pub origin: InputOrigin,
    #[serde(default)]
    pub effect: InputEffect,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    User,
    Parent,
    Shutdown,
    Superseded,
    ProcessLost,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum EndIntent {
    Completed,
    Interrupted(StopReason),
    Failed(Failure),
    Limited(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub kind: String,
    pub message: String,
}
impl From<&RuntimeError> for Failure {
    fn from(error: &RuntimeError) -> Self {
        Self {
            kind: error.kind.clone(),
            message: error.message.clone(),
        }
    }
}
impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            kind: "runtime".into(),
            message,
        }
    }
}
impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Preparing,
    CallingModel,
    ExecutingTools,
    AwaitingInput,
    Recovering,
    AwaitingMessages,
    JoiningChildren,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunOutcome {
    pub run_id: RunId,
    /// Scheduling intent. Consumers must use `resolution()` for the settled verdict.
    pub intent: EndIntent,
    pub final_answer: String,
    #[serde(default)]
    pub answer_message_ids: Vec<String>,
    pub steps: usize,
    pub cleanup_errors: Vec<String>,
    pub unknown_effects: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RunState {
    Queued,
    Active { stage: Stage },
    Draining { intent: EndIntent },
    Finished { outcome: RunOutcome },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunSnapshot {
    pub run_id: RunId,
    pub state: RunState,
    pub pending_inputs: usize,
    pub input_watermark: u64,
    pub active_work: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReceipt {
    AcceptedLocal,
    AlreadyStopping,
    AlreadyFinalizing,
    AlreadyFinished,
}

#[derive(Debug, Clone)]
pub enum StopReport {
    Finished(RunOutcome),
    Pending(RunSnapshot),
}

#[derive(Debug, Clone, Default)]
pub struct ShutdownReport {
    pub complete: bool,
    pub pending_agents: Vec<String>,
    pub pending_runs: Vec<RunSnapshot>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct RunLimits {
    pub max_steps: usize,
    pub max_parallel_tools: usize,
}

/// Memory admission bounds, independent of a Run's execution budget.
pub const MAX_PENDING_INPUTS: usize = 64;
pub const MAX_UNFINISHED_RUNS: usize = 64;
pub const RETAINED_FINISHED_RUNS: usize = 64;
impl Default for RunLimits {
    fn default() -> Self {
        Self {
            max_steps: usize::MAX,
            max_parallel_tools: 8,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ContextSnapshot {
    pub agent_id: String,
    pub run_id: RunId,
    pub step: usize,
    pub version: u64,
    pub input_watermark: u64,
    pub messages: Vec<RecordedMessage>,
    pub provider_continuation: bool,
}

#[derive(Serialize, Deserialize)]
pub struct ToolObservation {
    pub messages: Vec<RecordedMessage>,
    /// A deferred context transition, applied after tool results are recorded.
    #[serde(alias = "reset_context")]
    pub new_context: Option<Vec<RecordedMessage>>,
    pub unknown_effects: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionMode {
    Concurrent,
    Barrier,
}

/// A host policy can constrain execution, never rewrite the model's protocol.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PolicyDecision {
    Proceed,
    Limit(String),
    Reject(Failure),
}

/// A pure policy cannot start I/O, change calls, or fabricate completion.
pub trait AgentPolicy: Send + Sync {
    fn decide(&self, _proposed: &ModelObservation, _context: &ContextSnapshot) -> PolicyDecision {
        PolicyDecision::Proceed
    }
}
pub struct DefaultPolicy;
impl AgentPolicy for DefaultPolicy {}

/// In-process identity of the canonical tool object pool. It is intentionally
/// neither serializable nor interchangeable with a persisted resource key.
#[derive(Clone, Default)]
pub struct ToolDomainIdentity(std::sync::Arc<()>);
impl ToolDomainIdentity {
    pub fn same_domain(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}

mod source_bytes {
    use base64::Engine;
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(data: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&base64::engine::general_purpose::STANDARD.encode(data))
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        base64::engine::general_purpose::STANDARD
            .decode(String::deserialize(deserializer)?)
            .map_err(serde::de::Error::custom)
    }
}
