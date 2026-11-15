use crate::input::capture_user_content;
use crate::storage::PrivateDir;
use anyhow::Result;
use rig_core::message::UserContent;
use std::path::PathBuf;

#[derive(Clone)]
pub struct AgentInputPreparer {
    private_dir: PrivateDir,
}

impl AgentInputPreparer {
    pub fn new(private_dir: PrivateDir, _session_dir: impl Into<PathBuf>) -> Self {
        Self { private_dir }
    }

    pub async fn prepare(&self, input: Vec<UserContent>, run_id: &str) -> Result<Vec<UserContent>> {
        // The conversation codec owns durable large payloads. Replacing text
        // with a private file path here would lose the actual accepted input.
        capture_user_content(input, &self.private_dir, run_id).await
    }
}

#[async_trait::async_trait]
impl dolores_core::agent::ports::InputPort for AgentInputPreparer {
    async fn prepare(
        &self,
        content: Vec<UserContent>,
        run_id: &str,
        cancellation: tokio_util::sync::CancellationToken,
    ) -> dolores_core::agent::Result<Vec<UserContent>> {
        if cancellation.is_cancelled() {
            return Err(dolores_core::agent::RuntimeError::cancelled());
        }
        let prepared = AgentInputPreparer::prepare(self, content, run_id)
            .await
            .map_err(|e| dolores_core::agent::RuntimeError::new("input", e.to_string()))?;
        if cancellation.is_cancelled() {
            return Err(dolores_core::agent::RuntimeError::cancelled());
        }
        Ok(prepared)
    }
}
