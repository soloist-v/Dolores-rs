use crate::Result;
use crate::agent::{
    AgentFactory, AgentRunResult, ContextRebuildResult, ContextRebuilder, ExecutionAgent,
    RebuildRequest,
};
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
                .run_with_stop(pending.clone(), max_turns, stop_requested.clone())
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
                    let previous_context = self.agent.clone_context().await;
                    let reason = exc.to_string();
                    let pd = self.factory.private_dir();
                    self.emit_context_rebuild_start(&reason, self.generation_id + 1, depth)
                        .await;
                    let result = ContextRebuilder::new(self.factory.clone())
                        .rebuild(RebuildRequest {
                            private_dir: pd,
                            reason: reason.clone(),
                            budget: self.factory.config().rebuild_budget.clone(),
                            depth,
                            generation_id: self.generation_id + 1,
                        })
                        .await?;
                    let event = reboot_event(&result, &reason, self.factory.private_dir_id());
                    let mut next_context = result.context;
                    next_context.inherit_memory_from(&previous_context);
                    self.generation_id = result.generation_id;
                    self.reboot_depth = result.reboot_depth + 1;
                    self.agent.set_context(next_context).await;
                    if let Err(exc) = self.save_current_context_snapshot().await {
                        eprintln!("failed to save rebuilt Agent context snapshot: {exc:#}");
                        return Err(exc);
                    }
                    reboot_events.push(event.clone());
                    let conversation_log = self
                        .factory
                        .config()
                        .session_store
                        .conversation_path()
                        .await;
                    pending =
                        OneOrMany::one(UserContent::text(continuation_input(&conversation_log)));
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

fn reboot_event(result: &ContextRebuildResult, reason: &str, private_dir_id: &str) -> Value {
    json!({
        "generation_id": result.generation_id,
        "private_dir_id": private_dir_id,
        "reboot_depth": result.reboot_depth,
        "reason": reason,
        "fixed_artifact_path": result.fixed_artifact_path,
        "bootstrap_state": result.bootstrap_state,
        "validation": result.validation,
    })
}

fn continuation_input(conversation_log: &Path) -> String {
    format!(
        "Continue the unfinished task. The complete conversation history is available at {}; consult it only when the current context is insufficient to decide the next step.",
        conversation_log.as_posix_path()
    )
}
