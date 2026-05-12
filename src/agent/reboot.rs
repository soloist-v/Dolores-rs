use crate::agent::builder::{
    AgentBootstrapState, BOOTSTRAP_WORKING_PATH, BootstrapValidationReport,
    archive_bootstrap_state, serialize_reboot_snapshot, write_valid_bootstrap,
};
use crate::agent::{AgentFactory, ExecutionAgent, RebuildBudget};
use crate::storage::PrivateDir;
use anyhow::Result;
use chrono::Local;
use serde_json::Value;
use uuid::Uuid;

#[derive(Clone)]
pub struct AgentRebootResult {
    pub agent: ExecutionAgent,
    pub bootstrap_state: AgentBootstrapState,
    pub fixed_artifact_path: String,
    pub validation: BootstrapValidationReport,
    pub archived_artifact_path: String,
    pub archived_md_paths: Vec<String>,
    pub archive_dir: String,
    pub generation_id: usize,
    pub reboot_depth: usize,
}

pub struct AgentRebooter {
    factory: AgentFactory,
}

pub struct RebuildRequest {
    pub context_snapshot: Value,
    pub private_dir: PrivateDir,
    pub reason: String,
    pub budget: RebuildBudget,
    pub depth: usize,
    pub generation_id: usize,
    pub archive_dir: String,
}

impl AgentRebooter {
    pub fn new(factory: AgentFactory) -> Self {
        Self { factory }
    }

    pub async fn rebuild(&self, request: RebuildRequest) -> Result<AgentRebootResult> {
        let archived_md_paths = archive_reboot_markdown(
            &request.private_dir,
            &request.archive_dir,
            &request.context_snapshot,
            &request.reason,
            request.generation_id,
            request.depth,
        )
        .await?;
        let bootstrap_path = unique_bootstrap_path(request.generation_id, request.depth);
        let (state, validation) = write_valid_bootstrap(
            &request.private_dir,
            &bootstrap_path,
            &request.context_snapshot,
            request.budget.target_chars,
            request.budget.hard_max_chars,
        )
        .await?;
        let archived_artifact_path = archive_bootstrap_state(&request.private_dir, &bootstrap_path)
            .await
            .unwrap_or_default();
        let agent = self.factory.create_agent_from_bootstrap(state.clone());
        Ok(AgentRebootResult {
            agent,
            bootstrap_state: state,
            fixed_artifact_path: bootstrap_path,
            validation,
            archived_artifact_path,
            archived_md_paths,
            archive_dir: request
                .private_dir
                .root
                .join(&request.archive_dir)
                .display()
                .to_string(),
            generation_id: request.generation_id,
            reboot_depth: request.depth,
        })
    }
}

fn unique_bootstrap_path(generation_id: usize, depth: usize) -> String {
    if generation_id == 0 && depth == 0 {
        BOOTSTRAP_WORKING_PATH.to_string()
    } else {
        format!(
            "artifacts/rebuild-{generation_id}-depth-{depth}-{}/next-agent-bootstrap.json",
            Uuid::new_v4().simple()
        )
    }
}

async fn archive_reboot_markdown(
    private_dir: &PrivateDir,
    archive_dir: &str,
    snapshot: &Value,
    reason: &str,
    generation_id: usize,
    reboot_depth: usize,
) -> Result<Vec<String>> {
    let clean_dir = archive_dir.trim().trim_matches('/');
    let rel = format!(
        "{}/{}_{}.md",
        clean_dir,
        Local::now().format("%Y-%m-%d_%H-%M-%S"),
        Uuid::new_v4().simple()
    );
    let body = format!(
        "# Agent reboot handoff\n\n- generation_id: {generation_id}\n- reboot_depth: {reboot_depth}\n- reason: {}\n\n{}\n",
        if reason.is_empty() {
            "(not provided)"
        } else {
            reason
        },
        serialize_reboot_snapshot(snapshot)
    );
    let written = private_dir.write_file(&rel, &body).await?;
    Ok(vec![private_dir.absolute_path(&written).await?])
}
