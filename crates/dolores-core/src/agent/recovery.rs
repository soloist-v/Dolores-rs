use crate::agent::recent_assistant_signals::AssistantSignal;
use crate::agent::{AgentFactory, AgentLogRef, AgentRuntimeConfig};
use crate::storage::{PrivateDir, RunLog, SessionStore};
use crate::tools::subagent::SUBAGENT_TOOL_NAME;
use crate::utils::AsPosixPath;
use crate::{Error, Result};
use anyhow::Context;
use rig_core::OneOrMany;
use rig_core::message::UserContent;
use std::path::{Path, PathBuf};
use uuid::Uuid;

const MAX_RECOVERY_USER_INPUT_CHARS: usize = 1_500;
const MAX_RECOVERY_USER_INPUTS_CHARS: usize = 4_000;
const RECOVERY_AGENT_MAX_TURNS: usize = 6;

#[derive(Clone)]
pub struct AgentRecovery {
    config: RecoveryConfig,
}

#[derive(Clone)]
pub(crate) struct RecoveryConfig {
    pub(crate) base_config: AgentRuntimeConfig,
    pub(crate) system_prompt: String,
    pub(crate) identity: String,
    pub(crate) rules: Vec<String>,
}

pub(crate) struct RecoveryRequest<'a> {
    pub(crate) parent_agent_id: &'a str,
    pub(crate) parent_run_id: &'a str,
    pub(crate) conversation_log: &'a Path,
    pub(crate) recent_user_inputs: &'a [String],
    pub(crate) final_answer: Option<&'a str>,
    pub(crate) assistant_signals: &'a [AssistantSignal],
}

impl AgentRecovery {
    pub(crate) fn new(config: RecoveryConfig) -> Self {
        Self { config }
    }

    pub(crate) async fn recover_input(&self, request: RecoveryRequest<'_>) -> String {
        match self.try_recover_input(&request).await {
            Ok(input) => input,
            Err(exc) => {
                eprintln!("failed to recover Agent context with child agent: {exc:#}");
                fallback_recovery_input(
                    request.conversation_log,
                    request.recent_user_inputs,
                    request.final_answer,
                    request.assistant_signals,
                )
            }
        }
    }

    async fn try_recover_input(&self, request: &RecoveryRequest<'_>) -> Result<String> {
        let child_id = recovery_child_id(request.parent_agent_id, request.parent_run_id);
        let child_root = self
            .config
            .base_config
            .private_dir
            .root
            .join("recovery")
            .join(&child_id);
        let mut child = self.prepare_recovery_agent(child_id, child_root).await?;
        let input = recovery_agent_input(
            request.conversation_log,
            request.recent_user_inputs,
            request.final_answer,
            request.assistant_signals,
        );
        let result = Box::pin(child.run(
            OneOrMany::one(UserContent::text(input)),
            RECOVERY_AGENT_MAX_TURNS,
        ))
        .await;
        let result = result?;
        let summary = result.final_answer.trim();
        if summary.is_empty() {
            return Err(Error::msg("recovery agent returned an empty summary"));
        }
        Ok(continuation_input(summary))
    }

    async fn prepare_recovery_agent(
        &self,
        child_id: String,
        child_root: PathBuf,
    ) -> Result<crate::agent::AutonomousAgent> {
        tokio::fs::create_dir_all(&child_root)
            .await
            .with_context(|| {
                format!(
                    "failed to create recovery agent directory {}",
                    child_root.display()
                )
            })?;
        let session_db_path = child_root.join("session.sqlite");
        let conversation_path = child_root.join("conversation.jsonl");
        let session_store = SessionStore::create(child_root.clone())
            .await
            .context("failed to create recovery agent session store")?;
        let run_log = RunLog::init(&session_db_path)
            .await
            .context("failed to create recovery agent run log")?;
        let agent_logger = crate::agent::AgentLogger::new(
            AgentLogRef {
                id: child_id.clone(),
                session_db_path: session_db_path.clone(),
                conversation_path: conversation_path.clone(),
            },
            run_log,
            child_id.clone(),
        );
        let private_dir = PrivateDir::create(child_root.join("private"))
            .await
            .context("failed to create recovery agent private dir")?;

        let mut child_config = self.config.base_config.clone();
        child_config.agent_id = child_id.clone();
        child_config.private_dir_id = child_id;
        child_config.private_dir = private_dir;
        child_config.session_store = session_store;
        child_config.session_db_path = session_db_path;
        child_config.conversation_path = conversation_path;
        child_config.agent_logger = agent_logger;
        child_config.tool_registry_builder = child_config
            .tool_registry_builder
            .clone()
            .without_tool(SUBAGENT_TOOL_NAME);
        let factory = AgentFactory::create(child_config).await?;
        let context = factory.create_context(
            &self.config.system_prompt,
            &self.config.identity,
            self.config.rules.clone(),
        );
        factory.create_autonomous_agent(context).await
    }
}

fn fallback_recovery_input(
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

fn recovery_agent_input(
    conversation_log: &Path,
    recent_user_inputs: &[String],
    final_answer: Option<&str>,
    assistant_signals: &[AssistantSignal],
) -> String {
    let anchor_section = recovery_user_inputs_section(recent_user_inputs);
    let assistant_section = recovery_assistant_section(final_answer, assistant_signals);
    format!(
        "Recover the interrupted main agent state. Do not continue the original task, do not modify files, and do not perform implementation work.\n\n{anchor_section}{assistant_section}Answer only these three questions for the main agent:\n\nGoal: What is the original objective?\nCurrent state: What has been completed, what is in progress, and what caused or likely caused recovery?\nNext step: What is the next concrete action the main agent should take?\n\nUse the complete conversation log efficiently. First inspect only the tail at {}. Start small, such as the last 30-80 lines. If that is enough, stop reading history. If it is not enough, use at most two targeted searches for recent user requests, assistant text, reasoning/thinking, errors, file paths, or tool names. Prefer user messages, assistant text, and reasoning/thinking records. Avoid reading tool results unless you need exact command output, file content, or error details. Do not load the whole conversation log.\n\nInspect README.md and docs/ only if they are needed to resolve missing objective, decisions, constraints, progress, or next action. Do not update README.md or docs/ during recovery unless the recovered durable state is clearly stale.\n\nFinal answer format exactly:\nGoal: <one concise paragraph>\nCurrent state: <one concise paragraph>\nNext step: <one concise paragraph>",
        conversation_log.as_posix_path(),
    )
}

fn continuation_input(recovered_summary: &str) -> String {
    format!(
        "Continue the interrupted task from this recovered state.\n\n{recovered_summary}\n\nUse this recovered state as the working context. Do not repeat recovery unless the state is insufficient; continue with the next concrete action."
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

pub(crate) fn recovery_user_input_summary(input: &OneOrMany<UserContent>) -> String {
    truncate_recovery_text(
        &crate::input::summarize_user_content(input),
        MAX_RECOVERY_USER_INPUT_CHARS,
    )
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

fn recovery_child_id(parent_agent_id: &str, parent_run_id: &str) -> String {
    format!(
        "recovery-{}-{}-{}",
        slug_component(parent_agent_id),
        slug_component(parent_run_id),
        Uuid::new_v4().simple()
    )
}

fn slug_component(value: &str) -> String {
    let mut out = value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '-'
            }
        })
        .collect::<String>();
    while out.contains("--") {
        out = out.replace("--", "-");
    }
    let out = out.trim_matches('-');
    if out.is_empty() {
        "agent".to_string()
    } else {
        out.chars().take(48).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_agent_input_preserves_recovery_anchors() {
        let text = recovery_agent_input(
            Path::new("D:/session/conversation.jsonl"),
            &["start implementation".to_string()],
            Some("previous summary"),
            &[AssistantSignal {
                text: "recent text".to_string(),
                reasoning: "recent thinking".to_string(),
            }],
        );

        assert!(text.contains("objective anchor"));
        assert!(text.contains("start implementation"));
        assert!(text.contains("previous summary"));
        assert!(text.contains("recent text"));
        assert!(text.contains("recent thinking"));
        assert!(text.contains("conversation.jsonl"));
        assert!(text.contains("last 30-80 lines"));
        assert!(text.contains("Do not load the whole conversation log"));
    }

    #[test]
    fn recovery_agent_input_only_asks_three_questions() {
        let text = recovery_agent_input(Path::new("D:/session/conversation.jsonl"), &[], None, &[]);

        assert!(text.contains("Do not continue the original task"));
        assert!(text.contains("do not modify files"));
        assert!(text.contains("Goal:"));
        assert!(text.contains("Current state:"));
        assert!(text.contains("Next step:"));
        assert!(!text.contains("After recovering the minimum working state, continue"));
    }

    #[test]
    fn continuation_input_uses_summary_without_log_scanning_instructions() {
        let text = continuation_input(
            "Goal: finish tests\nCurrent state: build fixed\nNext step: run cargo test",
        );

        assert!(text.contains("Continue the interrupted task"));
        assert!(text.contains("Goal: finish tests"));
        assert!(text.contains("Next step: run cargo test"));
        assert!(!text.contains("conversation log"));
        assert!(!text.contains("last 30-80 lines"));
    }

    #[test]
    fn fallback_recovery_input_keeps_previous_direct_recovery_behavior() {
        let text = fallback_recovery_input(
            Path::new("D:/session/conversation.jsonl"),
            &["start implementation".to_string()],
            Some("previous summary"),
            &[AssistantSignal {
                text: "recent text".to_string(),
                reasoning: "recent thinking".to_string(),
            }],
        );

        assert!(text.contains("Continue the unfinished task"));
        assert!(text.contains("minimum state"));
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
