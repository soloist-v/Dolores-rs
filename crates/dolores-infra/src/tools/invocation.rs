use super::{
    Scope, Tool,
    resource::{ErasedLease, ResourceHandle, ResourceSpec},
};
use crate::storage::PrivateDir;
use std::{path::PathBuf, sync::Arc};
use tokio_util::sync::CancellationToken;

/// A fixed capability binding and the actual caller's context.
#[derive(Clone)]
pub struct Invocation {
    pub invocation_id: String,
    pub request_id: String,
    pub agent_id: String,
    pub tool_call_id: String,
    pub tool_name: String,
    pub run_id: String,
    pub workspace_root: PathBuf,
    pub private_dir: PrivateDir,
    pub scope: Arc<Scope>,
    pub stop_requested: Option<CancellationToken>,
    pub(crate) model_binding: Option<(crate::model::RigCompletionModel, crate::model::ModelProfile)>,
    pub(crate) admission: Option<dolores_core::agent::WorkContext>,
    pub(crate) binding: Option<Arc<Tool>>,
    pub(crate) leases: Arc<Vec<ErasedLease>>,
    pub(crate) mcp_bindings: Arc<std::collections::BTreeMap<String, Arc<super::mcp::McpBinding>>>,
}

impl Invocation {
    pub fn for_tool(name: impl Into<String>) -> Self {
        Self {
            invocation_id: uuid::Uuid::now_v7().to_string(),
            request_id: String::new(),
            agent_id: String::new(),
            tool_call_id: String::new(),
            tool_name: name.into(),
            run_id: String::new(),
            workspace_root: PathBuf::new(),
            private_dir: PrivateDir::new(""),
            scope: Scope::detached(),
            stop_requested: None,
            admission: None,
            model_binding: None,
            binding: None,
            leases: Arc::new(vec![]),
            mcp_bindings: Arc::default(),
        }
    }
    /// Report a compact stage. Payloads and outputs stay in conversation storage.
    pub fn progress(&self, stage: &str) {
        self.scope.domain.progress(&self.invocation_id, stage);
    }
    pub fn resource<R: ResourceSpec>(
        &self,
        handle: &ResourceHandle<R>,
    ) -> anyhow::Result<&R::State> {
        self.leases
            .iter()
            .find_map(|lease| lease.get(handle))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "resource {} was not leased for this invocation",
                    handle.id()
                )
            })
    }
    pub fn generations(&self) -> Vec<(String, u64)> {
        self.leases
            .iter()
            .map(|lease| (lease.id.clone(), lease.generation))
            .collect()
    }
    pub fn tool(&self) -> Option<&Arc<Tool>> {
        self.binding.as_ref()
    }
}
