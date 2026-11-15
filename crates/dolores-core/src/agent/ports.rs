//! Host ports. There are deliberately no database, transport, or product types here.
use super::{
    ContextSnapshot, ExecutionMode, ModelObservation, Result, ToolDomainIdentity, ToolObservation,
    WorkContext,
};
use async_trait::async_trait;
use rig_core::message::ToolCall;
use std::sync::Arc;

#[async_trait]
pub trait InputPort: Send + Sync {
    async fn prepare(
        &self,
        content: Vec<rig_core::message::UserContent>,
        run_id: &str,
        cancellation: tokio_util::sync::CancellationToken,
    ) -> Result<Vec<rig_core::message::UserContent>>;
}
pub struct IdentityInput;
#[async_trait]
impl InputPort for IdentityInput {
    async fn prepare(
        &self,
        content: Vec<rig_core::message::UserContent>,
        _run_id: &str,
        _cancellation: tokio_util::sync::CancellationToken,
    ) -> Result<Vec<rig_core::message::UserContent>> {
        Ok(content)
    }
}

#[async_trait]
pub trait ModelPort: Send + Sync {
    /// Freeze both the model and its exact tool bindings for this step.
    async fn prepare(&self, context: ContextSnapshot) -> Result<PreparedStep>;
    /// Optional host recovery is supervised like any other work.
    async fn recover(
        &self,
        _error: &super::RuntimeError,
        _work: WorkContext,
    ) -> Result<Option<Vec<super::RecordedMessage>>> {
        Ok(None)
    }
}

pub struct PreparedStep {
    /// Immutable host/SDK plan, recorded before any request is admitted.
    pub specification: serde_json::Value,
    pub model: Arc<dyn ModelRequest>,
    pub tools: Arc<dyn ToolPlan>,
    pub retries: usize,
    pub max_parallel_tools: usize,
}

#[async_trait]
pub trait ModelRequest: Send + Sync {
    /// Must not return while locally owned I/O is still running.
    async fn invoke(&self, work: WorkContext) -> Result<ModelObservation>;
}

#[async_trait]
pub trait ToolPlan: Send + Sync {
    fn execution_mode(&self, call: &ToolCall) -> ExecutionMode;
    /// Return exactly one matching result, followed by any synthetic user input.
    /// The runtime settles errors and prevented calls before the work commit.
    async fn execute(&self, call: ToolCall, work: WorkContext) -> Result<ToolObservation>;
}

#[async_trait]
pub trait ToolScope: Send + Sync {
    /// Opaque canonical domain identity; descendants must borrow this same Arc.
    fn domain_identity(&self) -> ToolDomainIdentity;
    /// Lifetime cancellation is separate from the unique resource owner.
    fn shutdown_signal(&self) -> tokio_util::sync::CancellationToken {
        tokio_util::sync::CancellationToken::new()
    }
    /// Close only resources owned by this scope. A borrowed child never closes root resources.
    async fn shutdown(&self, deadline: tokio::time::Instant) -> super::ShutdownReport;
}
