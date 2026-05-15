use crate::agent::builder::{
    AgentBootstrapState, AgentBuilderRequest, BootstrapValidationReport, archive_bootstrap_state,
    create_agent_builder_agent, load_valid_bootstrap_state, rebuild_task_text,
};
use crate::agent::{AgentFactory, RebuildBudget};
use crate::context::AgentContext;
use crate::storage::PrivateDir;
use crate::{Error, Result};
use std::path::Path;
use uuid::Uuid;

#[derive(Clone)]
pub struct ContextRebuildResult {
    pub context: AgentContext,
    pub bootstrap_state: AgentBootstrapState,
    pub fixed_artifact_path: String,
    pub validation: BootstrapValidationReport,
    pub archived_artifact_path: String,
    pub archived_md_path: String,
    pub archive_dir: String,
    pub generation_id: usize,
    pub reboot_depth: usize,
}

pub struct ContextRebuilder {
    factory: AgentFactory,
}

pub struct RebuildRequest {
    pub private_dir: PrivateDir,
    pub context_archive_path: String,
    pub context_archive_rel_path: String,
    pub reason: String,
    pub budget: RebuildBudget,
    pub depth: usize,
    pub generation_id: usize,
    pub rebuilder_archive_dir: String,
}

impl ContextRebuilder {
    pub fn new(factory: AgentFactory) -> Self {
        Self { factory }
    }

    pub async fn rebuild(&self, request: RebuildRequest) -> Result<ContextRebuildResult> {
        let bootstrap_path = unique_bootstrap_path(
            &request.budget.artifacts.bootstrap_working_path,
            request.generation_id,
            request.depth,
        );
        let mut builder = create_agent_builder_agent(
            &self.factory,
            AgentBuilderRequest {
                private_dir: request.private_dir.clone(),
                bootstrap_path: bootstrap_path.clone(),
                source_archive_path: request.context_archive_path.clone(),
                source_archive_rel_path: request.context_archive_rel_path.clone(),
                target_chars: request.budget.target_chars,
                hard_max_chars: request.budget.hard_max_chars,
                schema: request.budget.schema.clone(),
                reboot_depth: request.depth,
                archive_dir: request.rebuilder_archive_dir.clone(),
            },
        )
        .await?;
        let task = rebuild_task_text(
            &bootstrap_path,
            request.budget.target_chars,
            request.budget.hard_max_chars,
            &request.reason,
            &request.context_archive_path,
        );
        let builder_result = Box::pin(builder.run(&task, request.budget.max_builder_turns)).await;
        if let Err(exc) = builder_result {
            return Err(Error::BuilderRunFailed(exc.to_string()));
        }
        let (state, validation) = load_valid_bootstrap_state(
            &request.private_dir,
            &bootstrap_path,
            request.budget.target_chars,
            request.budget.hard_max_chars,
            &request.budget.schema,
        )
        .await?;
        let archived_artifact_path = archive_bootstrap_state(&request.private_dir, &bootstrap_path)
            .await
            .unwrap_or_default();
        let context = self.factory.create_context_from_bootstrap(state.clone());
        Ok(ContextRebuildResult {
            context,
            bootstrap_state: state,
            fixed_artifact_path: bootstrap_path,
            validation,
            archived_artifact_path,
            archived_md_path: request.context_archive_path,
            archive_dir: display_private_path(&request.private_dir, &request.rebuilder_archive_dir),
            generation_id: request.generation_id,
            reboot_depth: request.depth,
        })
    }
}

fn display_private_path(private_dir: &PrivateDir, path: &str) -> String {
    let path = Path::new(path);
    if path.is_absolute() {
        path.display().to_string()
    } else {
        private_dir.root.join(path).display().to_string()
    }
}

fn unique_bootstrap_path(working_path: &str, generation_id: usize, depth: usize) -> String {
    if generation_id == 0 && depth == 0 {
        return working_path.to_string();
    }
    format!(
        "artifacts/rebuild-{generation_id}-depth-{depth}-{}/next-agent-bootstrap.json",
        Uuid::new_v4().simple()
    )
}
