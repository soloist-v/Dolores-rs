use crate::Result;
use crate::agent::recent_assistant_signals::AssistantSignal;
use crate::agent::recovery_memory::RecoveryMemory;
use crate::agent::{AgentFactory, AgentRunResult, ExecutionAgent};
use crate::input::summarize_user_content;
use crate::model::{ModelProfile, RigCompletionModel};
use crate::utils::AsPosixPath;
use rig_core::OneOrMany;
use rig_core::message::UserContent;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{Arc, atomic::AtomicBool};

const MAX_RECOVERY_USER_INPUT_CHARS: usize = 1_500;
const MAX_RECOVERY_USER_INPUTS_CHARS: usize = 4_000;

pub struct AutonomousAgent {
    factory: AgentFactory,
    agent: ExecutionAgent,
    generation_id: usize,
    reboot_depth: usize,
    recovery_memory: RecoveryMemory,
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
            recovery_memory: RecoveryMemory::default(),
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
        let mut context = if let Some(restored) = config.session_store.load_context().await? {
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
        self.recovery_memory
            .record_user_input(recovery_user_input_summary(&user_input));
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
                    self.recovery_memory
                        .record_final_answer(&result.final_answer);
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
                    self.recovery_memory
                        .record_assistant_history(self.agent.clone_context().await.history());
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
                        &self.recovery_memory.user_inputs(),
                        self.recovery_memory.final_answer(),
                        &self.recovery_memory.assistant_progress(),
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

fn recovery_input(
    conversation_log: &Path,
    recent_user_inputs: &[String],
    final_answer: Option<&str>,
    assistant_signals: &[AssistantSignal],
) -> String {
    let anchor_section = recovery_user_inputs_section(recent_user_inputs);
    let assistant_section = recovery_assistant_section(final_answer, assistant_signals);
    format!(
        "Continue the unfinished task.\n\n{anchor_section}{assistant_section}Recover only the minimum state needed to continue: current objective, latest completed work, current blocker or interruption reason, next concrete action, and important constraints or user preferences.\n\nUse the complete conversation log efficiently. First inspect only the tail at {}. Start small, such as the last 30-80 lines. If that is enough, stop reading history. If it is not enough, use at most two targeted searches for recent user requests, assistant text, reasoning/thinking, errors, file paths, or tool names. Prefer user messages, assistant text, and reasoning/thinking records. Avoid reading tool results unless you need exact command output, file content, or error details. Do not load the whole conversation log.\n\nInspect README.md and docs/ only if they are needed to resolve missing objective, decisions, constraints, progress, or next action. Do not update README.md or docs/ during recovery unless the original task specifically requires it or the recovered durable state is clearly stale.\n\nAfter recovering the minimum working state, continue the original unfinished task. If recovery remains incomplete, continue with the safest next action and mention the uncertainty.",
        conversation_log.as_posix_path(),
    )
}

fn recovery_user_input_summary(input: &OneOrMany<UserContent>) -> String {
    truncate_recovery_text(
        &summarize_user_content(input),
        MAX_RECOVERY_USER_INPUT_CHARS,
    )
}

fn recovery_user_inputs_section(inputs: &[String]) -> String {
    let inputs = inputs
        .iter()
        .map(|input| input.trim())
        .filter(|input| !input.is_empty())
        .collect::<Vec<_>>();
    if inputs.is_empty() {
        return String::new();
    }

    let latest = inputs.last().expect("inputs is not empty");
    let mut section = format!(
        "Use this latest user request as the objective anchor:\n{}\n\n",
        latest.replace('\n', " ")
    );

    if inputs.len() == 1 {
        return section;
    }

    section.push_str("Recent user request history, oldest to newest:\n");
    for (index, input) in inputs.iter().enumerate() {
        let line = format!("{}. {}\n", index + 1, input.replace('\n', " "));
        if section.chars().count() + line.chars().count() > MAX_RECOVERY_USER_INPUTS_CHARS {
            section.push_str("...\n");
            break;
        }
        section.push_str(&line);
    }
    section.push('\n');
    section
}

fn recovery_assistant_section(
    final_answer: Option<&str>,
    assistant_signals: &[AssistantSignal],
) -> String {
    let mut section = String::new();
    if let Some(final_answer) = final_answer
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        section.push_str("Most recent completed-task final answer, if still relevant:\n");
        section.push_str(final_answer);
        section.push_str("\n\n");
    }

    let signals = assistant_signals
        .iter()
        .filter(|signal| !signal.text.trim().is_empty() || !signal.reasoning.trim().is_empty())
        .collect::<Vec<_>>();
    if signals.is_empty() {
        return section;
    }

    section.push_str("Recent assistant progress signals, oldest to newest:\n");
    for (index, signal) in signals.iter().enumerate() {
        section.push_str(&format!("{}. ", index + 1));
        if !signal.text.trim().is_empty() {
            section.push_str("text: ");
            section.push_str(signal.text.trim());
        }
        if !signal.reasoning.trim().is_empty() {
            if !signal.text.trim().is_empty() {
                section.push('\n');
                section.push_str("   ");
            }
            section.push_str("thinking: ");
            section.push_str(signal.reasoning.trim());
        }
        section.push('\n');
    }
    section.push('\n');
    section
}

fn truncate_recovery_text(text: &str, max_chars: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max_chars {
        return text.to_string();
    }

    let mut end = 0;
    for (count, (index, ch)) in text.char_indices().enumerate() {
        if count >= max_chars.saturating_sub(3) {
            break;
        }
        end = index + ch.len_utf8();
    }
    format!("{}...", text[..end].trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_input_points_to_docs_and_conversation_log() {
        let text = recovery_input(
            Path::new("D:/session/conversation.jsonl"),
            &["start implementation".to_string()],
            Some("previous summary"),
            &[AssistantSignal {
                text: "recent text".to_string(),
                reasoning: "recent thinking".to_string(),
            }],
        );
        assert!(!text.contains("reset"));
        assert!(text.contains("objective anchor"));
        assert!(text.contains("start implementation"));
        assert!(text.contains("previous summary"));
        assert!(text.contains("recent text"));
        assert!(text.contains("recent thinking"));
        assert!(text.contains("minimum state"));
        assert!(text.contains("last 30-80 lines"));
        assert!(text.contains("tail"));
        assert!(text.contains("README.md and docs/"));
        assert!(text.contains("conversation.jsonl"));
        assert!(text.contains("Do not load the whole conversation log"));
        assert!(text.contains("Avoid reading tool results unless"));
        assert!(text.contains("Do not update README.md or docs/ during recovery unless"));
        assert!(text.contains("continue the original unfinished task"));
    }

    #[test]
    fn recovery_user_inputs_section_lists_requests_oldest_to_newest() {
        let text = recovery_user_inputs_section(&[
            "first request".to_string(),
            "second request".to_string(),
        ]);

        assert!(text.contains("objective anchor"));
        assert!(text.contains("Use this latest user request as the objective anchor"));
        assert!(text.contains("second request"));
        assert!(text.contains("Recent user request history"));
        assert!(text.contains("1. first request"));
        assert!(text.contains("2. second request"));
    }

    #[test]
    fn recovery_text_truncates_on_char_boundary() {
        let text = truncate_recovery_text("一二三四五六", 5);
        assert_eq!(text, "一二...");
    }

    #[test]
    fn recovery_assistant_section_includes_final_answer_and_progress() {
        let text = recovery_assistant_section(
            Some("done"),
            &[AssistantSignal {
                text: "working".to_string(),
                reasoning: "plan next".to_string(),
            }],
        );

        assert!(text.contains("final answer"));
        assert!(text.contains("done"));
        assert!(text.contains("assistant progress signals"));
        assert!(text.contains("working"));
        assert!(text.contains("plan next"));
    }
}
