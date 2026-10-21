//! The domain's persistence contract. No SQL, transport, or process globals.
use crate::identity::*;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rig_core::{
    completion::{CompletionRequest, CompletionResponse},
    conversation::{ChangeRecord, Conversation},
    message::{ToolCall, UserContent},
    tool::ToolResult,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CommitError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("invalid change: {0}")]
    Invalid(String),
    #[error("storage unavailable: {0}")]
    Unavailable(String),
    #[error("storage corrupt or unsupported: {0}")]
    Corrupt(String),
}
pub type CommitResult<T> = Result<T, CommitError>;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Invalidation {
    Projects,
    Sessions,
    Project { id: ProjectId },
    Session { id: SessionId },
    Timeline { session: SessionId },
    Run { id: RunId },
    Invocation { id: InvocationId },
    Configuration,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitReceipt {
    pub version: StoreVersion,
    pub effect: CommitEffect,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CommitEffect {
    ProjectCreated {
        id: ProjectId,
    },
    SessionCreated {
        id: SessionId,
    },
    SessionChanged {
        id: SessionId,
        revision: u64,
        accepted_run: Option<RunId>,
    },
    WorkChanged {
        id: InvocationId,
    },
    Maintenance,
}
impl CommitReceipt {
    pub fn session_revision(&self) -> Option<u64> {
        match self.effect {
            CommitEffect::SessionCreated { .. } => Some(0),
            CommitEffect::SessionChanged { revision, .. } => Some(revision),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvalidationBatch {
    pub version: StoreVersion,
    pub keys: BTreeSet<Invalidation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot<T> {
    pub version: StoreVersion,
    pub data: T,
}

/// Constructed by the authenticated application command boundary, never a tool.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Command {
    pub principal: String,
    pub id: CommandId,
    /// Fingerprint of normalized semantic arguments, excluding generated IDs/time.
    pub fingerprint: [u8; 32],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    pub workspace: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewSession {
    pub id: SessionId,
    pub project: ProjectId,
    pub parent: Option<SessionId>,
    pub name: String,
    pub workspace: PathBuf,
    pub branch: BranchId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSnapshot {
    pub session: NewSession,
    pub revision: u64,
    pub context: ContextVersion,
    pub conversation: Conversation,
    pub deleted: bool,
    pub runs: Vec<RunRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Queued,
    Active,
    Answered,
    Stopped,
    Failed,
    BudgetExhausted,
    Interrupted,
}
impl RunStatus {
    pub const fn is_terminal(self) -> bool {
        !matches!(self, Self::Queued | Self::Active)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub id: RunId,
    pub session: SessionId,
    pub input: Vec<UserContent>,
    pub status: RunStatus,
    pub boot: Option<HostBootId>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum WorkSpec {
    Model {
        step: StepId,
        request: Box<CompletionRequest>,
    },
    Tool {
        step: StepId,
        occurrence: CallOccurrence,
        call: Box<ToolCall>,
        tool_id: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkPhase {
    Planned,
    Dispatching,
    Running,
    Settled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ContextAction {
    AppendUserContent { content: Vec<UserContent> },
    Reset { summary: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionProposal {
    pub run: RunId,
    pub step: StepId,
    pub branch: BranchId,
    pub action: ContextAction,
}

/// Preserve SDK facts; an unknown external outcome is a separate business fact.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum WorkOutcome {
    Model {
        response: Box<CompletionResponse>,
        complete: bool,
    },
    Tool {
        result: ToolResult,
        action: Option<ActionProposal>,
    },
    ExternalOutcomeUnknown {
        evidence: String,
    },
    NotExecuted {
        reason: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkRecord {
    pub id: InvocationId,
    pub session: SessionId,
    pub run: RunId,
    pub context: ContextVersion,
    pub spec: WorkSpec,
    pub phase: WorkPhase,
    pub outcome: Option<WorkOutcome>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversationEdit {
    pub expected: ContextVersion,
    pub run: RunId,
    pub changes: Vec<ChangeRecord>,
    /// Results actually supplied to this conversation, in the same transaction.
    pub observations: Vec<InvocationId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SessionChange {
    Rename { name: String },
    Enqueue { id: RunId, input: Vec<UserContent> },
    Activate { id: RunId, boot: HostBootId },
    Finish { id: RunId, status: RunStatus },
    Edit(ConversationEdit),
    PlanWork(WorkRecord),
    Tombstone,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionTransaction {
    pub expected_revision: u64,
    pub command: Option<Command>,
    pub changes: Vec<SessionChange>,
}

/// Implementations return only after the database transaction commits.
/// The permit is deliberately not Clone; a session actor owns it exclusively.
#[async_trait]
pub trait SessionCommitter: Send + Sync {
    fn session_id(&self) -> SessionId;
    async fn snapshot(&self) -> CommitResult<Snapshot<SessionSnapshot>>;
    async fn commit(&mut self, transaction: SessionTransaction) -> CommitResult<CommitReceipt>;
}

/// A worker may settle only the invocation it was issued, never conversation state.
#[async_trait]
pub trait WorkCommitter: Send + Sync {
    fn invocation_id(&self) -> InvocationId;
    async fn dispatching(&self) -> CommitResult<CommitReceipt>;
    async fn settle(&self, outcome: WorkOutcome) -> CommitResult<CommitReceipt>;
}
