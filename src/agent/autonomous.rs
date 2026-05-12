use crate::agent::{
    AgentFactory, AgentRebootResult, AgentRebooter, AgentRunResult, ExecutionAgent, RebuildRequest,
};
use crate::utils::DoloresError;
use anyhow::Result;
use serde_json::{Value, json};

pub struct AutonomousAgent {
    factory: AgentFactory,
    agent: ExecutionAgent,
    generation_id: usize,
    archive_dir: String,
}

impl AutonomousAgent {
    pub fn new(factory: AgentFactory, agent: ExecutionAgent) -> Self {
        Self {
            factory,
            agent,
            generation_id: 0,
            archive_dir: "artifacts/session-archives".into(),
        }
    }

    pub fn generation_id(&self) -> usize {
        self.generation_id
    }

    pub async fn context_snapshot(&self) -> Value {
        self.agent.context_snapshot().await
    }

    pub async fn run(&mut self, user_input: &str, max_turns: usize) -> Result<AgentRunResult> {
        let mut remaining_reboots = self
            .factory
            .config()
            .rebuild_budget
            .max_reboot_depth_per_user_message;
        let mut reboot_events = Vec::new();
        let mut pending = user_input.to_string();
        let mut depth = 0usize;
        loop {
            match self.agent.run(&pending, max_turns).await {
                Ok(mut result) => {
                    if !reboot_events.is_empty() {
                        reboot_events.extend(result.reboot_events);
                        result.reboot_events = reboot_events;
                    }
                    return Ok(result);
                }
                Err(exc) => {
                    if exc.downcast_ref::<DoloresError>().is_none() || remaining_reboots == 0 {
                        return Err(exc);
                    }
                    let reason = exc.to_string();
                    let pd = self.factory.private_dir().ok_or_else(|| {
                        anyhow::anyhow!("private_dir is required to reboot an Agent")
                    })?;
                    let snapshot = self.agent.context_snapshot().await;
                    let result = AgentRebooter::new(self.factory.clone())
                        .rebuild(RebuildRequest {
                            context_snapshot: snapshot,
                            private_dir: pd,
                            reason: reason.clone(),
                            budget: self.factory.config().rebuild_budget.clone(),
                            depth,
                            generation_id: self.generation_id + 1,
                            archive_dir: self.archive_dir.clone(),
                        })
                        .await?;
                    self.generation_id = result.generation_id;
                    self.agent = result.agent.clone();
                    let event = reboot_event(&result, &reason, self.factory.private_dir_id());
                    reboot_events.push(event.clone());
                    pending = continuation_input(user_input, &event);
                    remaining_reboots -= 1;
                    depth += 1;
                }
            }
        }
    }
}

fn reboot_event(result: &AgentRebootResult, reason: &str, private_dir_id: &str) -> Value {
    json!({
        "generation_id": result.generation_id,
        "private_dir_id": private_dir_id,
        "reboot_depth": result.reboot_depth,
        "reason": reason,
        "fixed_artifact_path": result.fixed_artifact_path,
        "archived_artifact_path": result.archived_artifact_path,
        "archived_md_paths": result.archived_md_paths,
        "archive_dir": result.archive_dir,
    })
}

fn continuation_input(original_user_input: &str, event: &Value) -> String {
    let paths = event["archived_md_paths"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str())
                .map(|s| format!("- {s}"))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "- (no archive path recorded)".into());
    format!(
        "Continue the user's task after an automatic Agent reboot.\n\nThe previous generation's handoff Markdown archive is available at:\n{paths}\n\nOriginal user request:\n{original_user_input}"
    )
}
