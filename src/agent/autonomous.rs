use crate::agent::builder::serialize_reboot_snapshot;
use crate::agent::{
    AgentFactory, AgentRunResult, ContextRebuildResult, ContextRebuilder, ExecutionAgent,
    RebuildRequest,
};
use crate::storage::PrivateDir;
use crate::{Error, Result};
use chrono::Local;
use serde_json::{Value, json};
use uuid::Uuid;

pub struct AutonomousAgent {
    factory: AgentFactory,
    agent: ExecutionAgent,
    generation_id: usize,
    archive_dir: String,
    reboot_depth: usize,
    last_context_archive_path: Option<String>,
}

impl AutonomousAgent {
    pub fn new(factory: AgentFactory, agent: ExecutionAgent) -> Self {
        Self::with_reboot_state(factory, agent, 0, "artifacts/session-archives".into(), 0)
    }

    pub fn with_reboot_state(
        factory: AgentFactory,
        agent: ExecutionAgent,
        generation_id: usize,
        archive_dir: String,
        reboot_depth: usize,
    ) -> Self {
        Self {
            factory,
            agent,
            generation_id,
            archive_dir,
            reboot_depth,
            last_context_archive_path: None,
        }
    }

    pub fn generation_id(&self) -> usize {
        self.generation_id
    }

    pub async fn context_snapshot(&self) -> Value {
        self.agent.context_snapshot().await
    }

    pub async fn run(&mut self, user_input: &str, max_turns: usize) -> Result<AgentRunResult> {
        let mut reboot_events = Vec::new();
        let mut pending = user_input.to_string();
        let mut depth = self.reboot_depth;
        loop {
            let run_result = self.agent.run(&pending, max_turns).await;
            let archive = match self.archive_current_context(&pending, depth).await {
                Ok(archive) => archive,
                Err(exc) => {
                    eprintln!("failed to archive Agent context: {exc:#}");
                    return Err(exc);
                }
            };
            self.last_context_archive_path = Some(archive.absolute_path.clone());
            match run_result {
                Ok(mut result) => {
                    if !reboot_events.is_empty() {
                        reboot_events.extend(result.reboot_events);
                        result.reboot_events = reboot_events;
                    }
                    return Ok(result);
                }
                Err(exc) => {
                    if !exc.is_rebootable() {
                        return Err(exc);
                    }
                    let previous_context = self.agent.clone_context().await;
                    let reason = exc.to_string();
                    let pd = self
                        .factory
                        .private_dir()
                        .ok_or(Error::PrivateDirRequiredForReboot)?;
                    let rebuilder_archive_dir = self
                        .factory
                        .config()
                        .app_config
                        .as_ref()
                        .map(|cfg| cfg.agent.rebuilder.profile.context_archive_dir.clone())
                        .unwrap_or_else(|| self.archive_dir.clone());
                    self.emit_context_rebuild_start(
                        &reason,
                        &archive.absolute_path,
                        self.generation_id + 1,
                        depth,
                    );
                    let result = ContextRebuilder::new(self.factory.clone())
                        .rebuild(RebuildRequest {
                            private_dir: pd,
                            context_archive_path: archive.absolute_path,
                            context_archive_rel_path: archive.relative_path,
                            reason: reason.clone(),
                            budget: self.factory.config().rebuild_budget.clone(),
                            depth,
                            generation_id: self.generation_id + 1,
                            rebuilder_archive_dir,
                        })
                        .await?;
                    let event = reboot_event(&result, &reason, self.factory.private_dir_id());
                    let mut next_context = result.context;
                    next_context.inherit_memory_from(&previous_context);
                    self.generation_id = result.generation_id;
                    self.reboot_depth = result.reboot_depth + 1;
                    self.agent.set_context(next_context).await;
                    reboot_events.push(event.clone());
                    pending = continuation_input(user_input, &event);
                    depth += 1;
                }
            }
        }
    }

    fn emit_context_rebuild_start(
        &self,
        reason: &str,
        context_archive_path: &str,
        generation_id: usize,
        reboot_depth: usize,
    ) {
        if let Some(handler) = &self.factory.config().on_event {
            handler(
                "context_rebuild_start",
                json!({
                    "phase": "rebuild",
                    "generation_id": generation_id,
                    "reboot_depth": reboot_depth,
                    "reason": reason,
                    "archived_md_path": context_archive_path,
                }),
            );
        }
    }

    pub fn last_context_archive_path(&self) -> Option<&str> {
        self.last_context_archive_path.as_deref()
    }

    async fn archive_current_context(
        &self,
        reason: &str,
        reboot_depth: usize,
    ) -> Result<ContextArchiveRecord> {
        let private_dir = self
            .factory
            .private_dir()
            .ok_or(Error::PrivateDirRequiredForReboot)?;
        archive_context_markdown(
            &private_dir,
            &self.archive_dir,
            &self.agent.context_snapshot().await,
            reason,
            self.generation_id,
            reboot_depth,
        )
        .await
    }
}

#[derive(Debug, Clone)]
pub struct ContextArchiveRecord {
    pub relative_path: String,
    pub absolute_path: String,
}

pub async fn archive_context_markdown(
    private_dir: &PrivateDir,
    archive_dir: &str,
    snapshot: &Value,
    reason: &str,
    generation_id: usize,
    reboot_depth: usize,
) -> Result<ContextArchiveRecord> {
    let clean_dir = archive_dir.trim().trim_matches('/');
    if clean_dir.is_empty() {
        return Err(Error::msg("context_archive_dir must not be empty"));
    }
    let rel = format!(
        "{}/{}_reboot-{:03}_{}.md",
        clean_dir,
        Local::now().format("%Y-%m-%d_%H-%M-%S"),
        reboot_depth,
        Uuid::new_v4().simple()
    );
    let body = format!(
        "# Agent context archive\n\n- generation_id: {generation_id}\n- reboot_depth: {reboot_depth}\n- reason: {}\n\n{}\n",
        if reason.trim().is_empty() {
            "(not provided)"
        } else {
            reason.trim()
        },
        serialize_reboot_snapshot(snapshot)
    );
    let written = private_dir.write_file(&rel, &body).await?;
    let absolute_path = private_dir.absolute_path(&written).await?;
    Ok(ContextArchiveRecord {
        relative_path: written,
        absolute_path,
    })
}

fn reboot_event(result: &ContextRebuildResult, reason: &str, private_dir_id: &str) -> Value {
    json!({
        "generation_id": result.generation_id,
        "private_dir_id": private_dir_id,
        "reboot_depth": result.reboot_depth,
        "reason": reason,
        "fixed_artifact_path": result.fixed_artifact_path,
        "archived_artifact_path": result.archived_artifact_path,
        "archived_md_path": result.archived_md_path,
        "bootstrap_state": result.bootstrap_state,
        "validation": result.validation,
        "archive_dir": result.archive_dir,
    })
}

fn continuation_input(_original_user_input: &str, event: &Value) -> String {
    let path = event["archived_md_path"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or("(no archive path recorded)");
    let paths = format!("- {path}");
    format!(
        "Continue after an automatic Agent reboot.\n\nUse the current goal and current progress in the system context as the source of truth. The previous generation's Markdown archive is available if you need details:\n{paths}\n\nDecide the next step yourself from the current goal and progress.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn archive_context_markdown_returns_relative_and_absolute_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let private_dir = PrivateDir::create(tmp.path().join(".dolores"))
            .await
            .unwrap();
        let archive = archive_context_markdown(
            &private_dir,
            "artifacts/session-archives",
            &serde_json::json!({"history": []}),
            "reason",
            1,
            0,
        )
        .await
        .unwrap();
        assert!(std::path::Path::new(&archive.absolute_path).is_absolute());
        assert!(
            archive
                .relative_path
                .starts_with("artifacts/session-archives/")
        );
        assert!(archive.relative_path.ends_with(".md"));
    }
}
