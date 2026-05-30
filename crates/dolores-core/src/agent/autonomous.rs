use crate::Result;
use crate::agent::{AgentFactory, AgentRunResult, ExecutionAgent};
use crate::model::{ModelProfile, RigCompletionModel};
use crate::utils::AsPosixPath;
use rig_core::OneOrMany;
use rig_core::message::UserContent;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{Arc, atomic::AtomicBool};

pub struct AutonomousAgent {
    factory: AgentFactory,
    agent: ExecutionAgent,
    generation_id: usize,
    reboot_depth: usize,
}

impl AutonomousAgent {
    pub fn new(factory: AgentFactory, agent: ExecutionAgent) -> Self {
        Self::with_reboot_state(factory, agent, 0, 0)
    }

    pub fn with_reboot_state(
        factory: AgentFactory,
        agent: ExecutionAgent,
        generation_id: usize,
        reboot_depth: usize,
    ) -> Self {
        Self {
            factory,
            agent,
            generation_id,
            reboot_depth,
        }
    }

    pub fn generation_id(&self) -> usize {
        self.generation_id
    }

    pub async fn context_snapshot(&self) -> Value {
        self.agent.context_snapshot().await
    }

    pub async fn set_model(&mut self, model: RigCompletionModel, model_profile: ModelProfile) {
        self.factory.set_model(model, model_profile);
        let context = self.agent.clone_context().await;
        self.agent = self.factory.create_execution_agent(context);
    }

    pub async fn reload_context_from_store(&mut self) -> Result<()> {
        let config = self.factory.config();
        let mut context =
            if let Some(restored) = config.session_store.load_context(config.max_facts).await? {
                restored
            } else {
                let profile = config
                    .app_config
                    .as_ref()
                    .map(|cfg| cfg.agent.profile.clone())
                    .unwrap_or_default();
                self.factory.create_context(
                    &profile.system_prompt,
                    &profile.identity,
                    profile.rules.clone(),
                )
            };
        if let Some(root) = &config.workspace_root {
            context.set_workspace(root.as_posix_path());
        }
        self.agent = self.factory.create_execution_agent(context);
        Ok(())
    }

    pub async fn run(
        &mut self,
        user_input: OneOrMany<UserContent>,
        max_turns: usize,
    ) -> Result<AgentRunResult> {
        self.run_with_stop(user_input, max_turns, None).await
    }

    pub async fn run_with_stop(
        &mut self,
        user_input: OneOrMany<UserContent>,
        max_turns: usize,
        stop_requested: Option<Arc<AtomicBool>>,
    ) -> Result<AgentRunResult> {
        let mut reboot_events = Vec::new();
        let mut pending = user_input;
        let mut depth = self.reboot_depth;
        loop {
            let run_result = self
                .agent
                .run_with_stop(pending, max_turns, stop_requested.clone())
                .await;
            if let Err(exc) = self.save_current_context_snapshot().await {
                eprintln!("failed to save Agent context snapshot: {exc:#}");
                return Err(exc);
            }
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
                    let reason = exc.to_string();
                    self.emit_context_rebuild_start(&reason, self.generation_id + 1, depth)
                        .await;
                    let conversation_log = self
                        .factory
                        .config()
                        .session_store
                        .conversation_path()
                        .await;
                    self.agent.reset_context_history().await;
                    self.generation_id += 1;
                    self.reboot_depth = depth + 1;
                    if let Err(exc) = self.save_current_context_snapshot().await {
                        eprintln!("failed to save reset Agent context snapshot: {exc:#}");
                        return Err(exc);
                    }
                    let event = reboot_event(
                        self.generation_id,
                        self.reboot_depth,
                        &reason,
                        self.factory.private_dir_id(),
                        &conversation_log,
                    );
                    reboot_events.push(event.clone());
                    pending = OneOrMany::one(UserContent::text(recovery_input(
                        &conversation_log,
                        &reason,
                    )));
                    depth += 1;
                }
            }
        }
    }

    async fn emit_context_rebuild_start(
        &self,
        reason: &str,
        generation_id: usize,
        reboot_depth: usize,
    ) {
        self.factory.config().run_logger.context_rebuild_start(
            generation_id as i64,
            reboot_depth as i64,
            reason,
        );
    }

    async fn save_current_context_snapshot(&self) -> Result<()> {
        self.factory
            .config()
            .session_store
            .save_context(&self.agent.clone_context().await)
            .await?;
        Ok(())
    }
}

fn reboot_event(
    generation_id: usize,
    reboot_depth: usize,
    reason: &str,
    private_dir_id: &str,
    conversation_log: &Path,
) -> Value {
    json!({
        "generation_id": generation_id,
        "private_dir_id": private_dir_id,
        "reboot_depth": reboot_depth,
        "reason": reason,
        "strategy": "reset_history",
        "conversation_jsonl": conversation_log.as_posix_path(),
    })
}

fn recovery_input(conversation_log: &Path, reason: &str) -> String {
    let reason = reason.trim();
    let reason_text = if reason.is_empty() {
        String::new()
    } else {
        format!("\n\nReset reason: {reason}")
    };
    format!(
        "Continue the unfinished task after a context reset.{reason_text}\n\nUse README.md and docs/ as the durable project state. If the current context is insufficient, inspect the tail of the complete conversation log at {} and use targeted search instead of loading the whole file. If README.md or docs/ are stale or missing durable objective, constraint, decision, progress, blocker, or next action, update the appropriate file. Do not update docs just to satisfy this recovery step. Then continue the original task.",
        conversation_log.as_posix_path(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_input_points_to_docs_and_conversation_log() {
        let text = recovery_input(Path::new("D:/session/conversation.jsonl"), "too large");
        assert!(text.contains("context reset"));
        assert!(text.contains("README.md and docs/"));
        assert!(text.contains("conversation.jsonl"));
        assert!(text.contains("Do not update docs just to satisfy"));
    }
}
