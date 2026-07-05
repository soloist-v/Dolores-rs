use crate::agent::factory::create_agent;
use crate::agent::AgentManager;
use crate::database::model::{AgentKind, ConversationData, SessionData, Table, WorkspaceKind};
use crate::storage::{DataHome, SessionStore};
use crate::tools::ToolRegistry;
use crate::utils::AsPosixPath;
use crate::{Error, Result};
use rig_core::completion::Message;
use rig_core::message::UserContent;
use rig_core::OneOrMany;
use sqlx::SqlitePool;
use std::path::PathBuf;
use std::sync::{atomic::AtomicBool, Arc};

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

pub(crate) struct AgentRecovery {
    workspace_path: PathBuf,
    workspace_kind: WorkspaceKind,
    parent_sess_store: SessionStore,
    data_home: DataHome,
    agent_manager: AgentManager,
}

pub(crate) struct RecoveryRequest<'a> {
    // 根据id就能从数conversation表查询对话记录
    pub(crate) agent_id: &'a str,
    pub(crate) stop_requested: Option<Arc<AtomicBool>>,
}

impl AgentRecovery {
    pub(crate) fn new(
        workspace_path: PathBuf,
        workspace_kind: WorkspaceKind,
        parent_sess_store: SessionStore,
        data_home: DataHome,
        agent_manager: AgentManager,
    ) -> Self {
        Self {
            workspace_path,
            workspace_kind,
            parent_sess_store,
            data_home,
            agent_manager,
        }
    }

    pub(crate) async fn recover_input(&self, request: RecoveryRequest<'_>) -> String {
        match self.try_recover_input(&request).await {
            Ok(input) => input,
            Err(exc) => {
                crate::error!("failed to recover Agent context with child agent: {exc:#}");
                fallback_recovery_input(self.parent_sess_store.conversation_pool())
                    .await
                    .unwrap_or("continue".to_string())
            }
        }
    }

    async fn try_recover_input(&self, request: &RecoveryRequest<'_>) -> Result<String> {
        let sess_store = self.parent_sess_store.create_subsession().await?;
        let workspace = self.workspace_path.clone();
        let now = chrono::Utc::now();
        let sess = SessionData {
            id: sess_store.session_id().to_string(),
            name: format!("recovery-{}", now),
            agent_kind: AgentKind::Recovery,
            parent_id: Some(request.agent_id.to_string()),
            current_model_id: None,
            workspace_path: workspace.as_posix_path(),
            workspace_kind: self.workspace_kind.clone(),
            session_dir: sess_store.root().as_posix_path(),
            status: Default::default(),
            metadata: Default::default(),
            conversation_path: sess_store.conversation_db().as_posix_path(),
            created_at: now.clone(),
            updated_at: now,
        };
        sess.upsert(self.data_home.db_pool()).await?;
        let mut tools = ToolRegistry::default();
        tools.merge(crate::tools::base::create_base_tools(&workspace).await?)?;
        let mut child = create_agent(
            RECOVERY_SYSTEM_PROMPT.to_string(),
            "ChatAgent".to_string(),
            vec![],
            sess,
            &self.data_home,
            &self.agent_manager,
            Some(sess_store),
            tools,
            false,
        )
        .await?;
        let input = recovery_agent_input(self.parent_sess_store.conversation_pool()).await?;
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
}

async fn fallback_recovery_input(parent_conversation_pool: &SqlitePool) -> Result<String> {
    let recent_user_inputs =
        ConversationData::recent_user_inputs(parent_conversation_pool, 3).await?;
    let (recent_assistant_sections, final_answer) =
        ConversationData::recent_assistant_sections(parent_conversation_pool, 3).await?;
    let anchor_section = recovery_user_inputs_section(recent_user_inputs);
    let assistant_section = recovery_assistant_section(recent_assistant_sections, final_answer);
    // format!(
    //     "Continue the unfinished task.\n\n{anchor_section}{assistant_section}Recover only the minimum state needed to continue: current objective, latest completed work, current blocker or interruption reason, next concrete action, and important constraints or user preferences.\n\nFirst rely on the anchors above; they are usually enough to continue. Only when they are insufficient, inspect the tail of the conversation log at {} with the read_file tool's tail_lines option (never shell_command, Get-Content, or ConvertFrom-Json). If that is still not enough, use at most two targeted searches for recent user requests, assistant text, reasoning/thinking, errors, file paths, or tool names. Prefer user messages, assistant text, and reasoning/thinking records. Avoid reading tool results unless you need exact command output, file content, or error details. Do not load the whole conversation log.\n\nInspect README.md and docs/ only if they are needed to resolve missing objective, decisions, constraints, progress, or next action. Do not update README.md or docs/ during recovery unless the original task specifically requires it or the recovered durable state is clearly stale.\n\nAfter recovering the minimum working state, continue the original unfinished task. If recovery remains incomplete, continue with the safest next action and mention the uncertainty.",
    //     conversation_log.as_posix_path(),
    // )
    todo!("现在过去的对话记录只能从数据库查询了")
}

async fn recovery_agent_input(parent_conversation_pool: &SqlitePool) -> Result<String> {
    let recent_user_inputs =
        ConversationData::recent_user_inputs(parent_conversation_pool, 3).await?;
    let (recent_assistant_sections, final_answer) =
        ConversationData::recent_assistant_sections(parent_conversation_pool, 3).await?;
    let anchor_section = recovery_user_inputs_section(recent_user_inputs);
    let assistant_section = recovery_assistant_section(recent_assistant_sections, final_answer);
    // Ok(format!(
    //     "Known conversation records between the agent and the user:\n\n# recent_user_inputs\n{anchor_section}# assistant_signals\n{assistant_section}# conversation_log\n{}\n\nAnswer mainly from recent_user_inputs and assistant_signals above; they are usually enough on their own. Only when those anchors are insufficient, minimize reading by inspecting the end of conversation_log with the read_file tool's tail_lines option (never shell_command, Get-Content, or ConvertFrom-Json), and do not load the whole file. Investigate only: do not modify files, run commands, or perform the task; just answer these three questions:\n1. What was the user's latest task?\n2. What is the current progress and status of the task?\n3. What should be done next?",
    // ))
    todo!()
}

fn recovery_user_inputs_section(data: Vec<ConversationData>) -> String {
    let mut inputs = vec![];
    for c in data {
        if let Message::User { content } = c.message {
            if let UserContent::Text(text) = content.first() {
                inputs.push(text.to_string());
            }
        }
    }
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
    assistant_messages: Vec<ConversationData>,
    final_answer: Option<ConversationData>,
) -> String {
    let mut assistant_signals = vec![];
    for c in assistant_messages {
        if let Message::User { content } = c.message {
            if let UserContent::Text(text) = content.first() {
                assistant_signals.push(text);
            }
        }
    }
    let final_answer = match final_answer {
        None => {
            return String::new();
        }
        Some(c) => 'a: {
            if let Message::User { content } = c.message {
                if let UserContent::Text(text) = content.first() {
                    break 'a text.to_string();
                }
            }
            "".to_string()
        }
    };
    let mut section = String::new();
    if !final_answer.is_empty() {
        section.push_str("Most recent completed-task final answer, if still relevant:\n");
        section.push_str(final_answer.as_str());
        section.push_str("\n\n");
    }
    let signals = assistant_signals
        .iter()
        .filter(|signal| !signal.text.trim().is_empty())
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
