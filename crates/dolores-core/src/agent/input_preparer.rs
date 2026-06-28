use crate::input::{externalize_large_user_input, materialize_user_content};
use anyhow::Result;
use rig_core::message::UserContent;
use rig_core::OneOrMany;
use std::path::PathBuf;

#[derive(Clone)]
pub(crate) struct AgentInputPreparer {
    private_dir: PathBuf,
    session_dir: PathBuf,
}

impl AgentInputPreparer {
    pub(crate) fn new(private_dir: impl Into<PathBuf>, session_dir: impl Into<PathBuf>) -> Self {
        Self {
            private_dir: private_dir.into(),
            session_dir: session_dir.into(),
        }
    }

    pub(crate) async fn prepare(
        &self,
        input: OneOrMany<UserContent>,
        run_id: &str,
    ) -> Result<OneOrMany<UserContent>> {
        let materialized = materialize_user_content(input, &self.private_dir, run_id).await?;
        externalize_large_user_input(materialized, &self.session_dir).await
    }
}
