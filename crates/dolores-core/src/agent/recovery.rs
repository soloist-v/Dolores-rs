use crate::agent::recent_assistant_signals::AssistantSignal;
use crate::agent::{AgentFactory, AgentLogRef, AgentRuntimeConfig};
use crate::storage::{PrivateDir, RunLog, SessionStore};
use crate::utils::AsPosixPath;
use crate::{Error, Result};
use anyhow::Context;
use rig_core::message::UserContent;
use rig_core::OneOrMany;
use std::path::{Path, PathBuf};
use std::sync::{atomic::AtomicBool, Arc};
use uuid::Uuid;

const MAX_RECOVERY_USER_INPUT_CHARS: usize = 1_500;
const MAX_RECOVERY_USER_INPUTS_CHARS: usize = 4_000;
const RECOVERY_AGENT_MAX_TURNS: usize = usize::MAX;

/// Read-only tools the recovery agent is allowed to use. The recovery agent only
/// investigates existing records to answer questions; it must never modify the
/// workspace or run commands, so write/exec tools are deliberately excluded.
pub(crate) const RECOVERY_AGENT_TOOLS: &[&str] =
    &["current_time", "list_files", "glob", "read_file", "rg"];

/// Dedicated system prompt for the recovery agent. It is an investigator, not an
/// executor: it inspects history/files with read-only tools and answers questions.
pub(crate) const RECOVERY_SYSTEM_PROMPT: &str = r#"You are a recovery investigator for this workspace.

Your only job is to inspect existing records (the conversation log, source files, docs) and report what you find. You investigate and answer the questions you are asked; you never carry out the user's task yourself.

Hard constraints:
- Do NOT modify anything: never create, edit, patch, or delete files, and never run commands or scripts.
- Do NOT implement, fix, build, or continue the task. Producing code or changes is out of scope, even if it seems helpful.
- You only have read-only investigation tools: current_time, list_files, glob, read_file, rg.
- Investigate efficiently: rely first on the anchors provided in the request; read only the minimum extra context needed and avoid loading whole large files.

Finish by giving a concise, factual answer to the questions in the request."#;

#[derive(Clone)]
pub(crate) struct AgentRecovery {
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
    pub(crate) conversation_log: &'a Path,
    pub(crate) recent_user_inputs: &'a [String],
    pub(crate) final_answer: Option<&'a str>,
    pub(crate) assistant_signals: &'a [AssistantSignal],
    pub(crate) stop_requested: Option<Arc<AtomicBool>>,
}

impl AgentRecovery {
    pub(crate) fn new(config: RecoveryConfig) -> Self {
        Self { config }
    }

    pub(crate) async fn recover_input(&self, request: RecoveryRequest<'_>) -> String {
        match self.try_recover_input(&request).await {
            Ok(input) => input,
            Err(exc) => {
                crate::error!("failed to recover Agent context with child agent: {exc:#}");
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
        let child_id = Uuid::new_v4().simple().to_string();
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
        let result = Box::pin(child.run_with_stop(
            OneOrMany::one(UserContent::text(input)),
            RECOVERY_AGENT_MAX_TURNS,
            request.stop_requested.clone(),
            true,
        ))
        .await;
        let result = result?;
        let summary = result.final_answer.trim();
        if summary.is_empty() {
            return Err(Error::msg("recovery agent returned an empty summary"));
        }
        Ok(summary.to_string())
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
        child_config.tool_registry_builder = child_config.tool_registry_builder.clone();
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
        "Continue the unfinished task.\n\n{anchor_section}{assistant_section}Recover only the minimum state needed to continue: current objective, latest completed work, current blocker or interruption reason, next concrete action, and important constraints or user preferences.\n\nFirst rely on the anchors above; they are usually enough to continue. Only when they are insufficient, inspect the tail of the conversation log at {} with the read_file tool's tail_lines option (never shell_command, Get-Content, or ConvertFrom-Json). If that is still not enough, use at most two targeted searches for recent user requests, assistant text, reasoning/thinking, errors, file paths, or tool names. Prefer user messages, assistant text, and reasoning/thinking records. Avoid reading tool results unless you need exact command output, file content, or error details. Do not load the whole conversation log.\n\nInspect README.md and docs/ only if they are needed to resolve missing objective, decisions, constraints, progress, or next action. Do not update README.md or docs/ during recovery unless the original task specifically requires it or the recovered durable state is clearly stale.\n\nAfter recovering the minimum working state, continue the original unfinished task. If recovery remains incomplete, continue with the safest next action and mention the uncertainty.",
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
        "Known conversation records between the agent and the user:\n\n# recent_user_inputs\n{anchor_section}# assistant_signals\n{assistant_section}# conversation_log\n{}\n\nAnswer mainly from recent_user_inputs and assistant_signals above; they are usually enough on their own. Only when those anchors are insufficient, minimize reading by inspecting the end of conversation_log with the read_file tool's tail_lines option (never shell_command, Get-Content, or ConvertFrom-Json), and do not load the whole file. Investigate only: do not modify files, run commands, or perform the task; just answer these three questions:\n1. What was the user's latest task?\n2. What is the current progress and status of the task?\n3. What should be done next?",
        conversation_log.as_posix_path(),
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

        assert!(text.contains("# recent_user_inputs"));
        assert!(text.contains("# assistant_signals"));
        assert!(text.contains("# conversation_log"));
        assert!(text.contains("objective anchor"));
        assert!(text.contains("start implementation"));
        assert!(text.contains("previous summary"));
        assert!(text.contains("recent text"));
        assert!(text.contains("recent thinking"));
        assert!(text.contains("conversation.jsonl"));
        assert!(text.contains("minimize reading by inspecting the end of conversation_log"));
        assert!(text.contains("read_file"));
        assert!(text.contains("never shell_command, Get-Content, or ConvertFrom-Json"));
        assert!(text.contains("Answer mainly from recent_user_inputs and assistant_signals"));
        assert!(text.contains("do not modify files, run commands, or perform the task"));
    }

    #[test]
    fn recovery_agent_input_only_asks_three_questions() {
        let text = recovery_agent_input(Path::new("D:/session/conversation.jsonl"), &[], None, &[]);

        assert!(text.contains("answer these three questions"));
        assert!(text.contains("1. What was the user's latest task?"));
        assert!(text.contains("2. What is the current progress and status of the task?"));
        assert!(text.contains("3. What should be done next?"));
        assert!(!text.contains("Recover"));
        assert!(!text.contains("recovery"));
        assert!(!text.contains("After recovering the minimum working state, continue"));
        assert!(text.contains("read_file"));
        assert!(text.contains("do not modify files, run commands, or perform the task"));
        assert!(text.chars().count() < 1_000);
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
        assert!(text.contains("read_file"));
        assert!(text.contains("never shell_command, Get-Content, or ConvertFrom-Json"));
    }

    #[test]
    fn recovery_agent_tools_are_read_only() {
        for tool in ["current_time", "list_files", "glob", "read_file", "rg"] {
            assert!(RECOVERY_AGENT_TOOLS.contains(&tool), "missing {tool}");
        }
        for tool in [
            "write_file",
            "edit_file",
            "patch_file",
            "delete_path",
            "shell_command",
            "terminal",
            "subagent",
        ] {
            assert!(
                !RECOVERY_AGENT_TOOLS.contains(&tool),
                "{tool} must not be allowed during recovery"
            );
        }
    }

    #[test]
    fn recovery_system_prompt_forbids_execution() {
        assert!(RECOVERY_SYSTEM_PROMPT.contains("recovery investigator"));
        assert!(RECOVERY_SYSTEM_PROMPT.contains("Do NOT modify anything"));
        assert!(RECOVERY_SYSTEM_PROMPT.contains("never run commands"));
        assert!(RECOVERY_SYSTEM_PROMPT.contains("read-only investigation tools"));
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
