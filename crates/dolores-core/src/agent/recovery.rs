use crate::agent::factory::create_agent;
use crate::agent::AgentManager;
use crate::database::model::{AgentKind, ConversationData, SessionData, Table, WorkspaceKind};
use crate::input::message_user_content_summary;
use crate::storage::{DataHome, SessionStore};
use crate::tools::configured::recovery::create_recovery_tools;
use crate::tools::ToolRegistry;
use crate::utils::AsPosixPath;
use crate::{Error, Result};
use rig_core::message::UserContent;
use rig_core::OneOrMany;
use sqlx::SqlitePool;
use std::path::PathBuf;
use std::sync::{atomic::AtomicBool, Arc};
use tokio_util::sync::CancellationToken;

const MAX_RECOVERY_USER_INPUT_CHARS: usize = 1_500;
const MAX_RECOVERY_USER_INPUTS_CHARS: usize = 4_000;
const RECOVERY_AGENT_MAX_TURNS: usize = usize::MAX;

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
    pub(crate) stop_requested: Option<CancellationToken>,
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
        tools.merge(
            create_recovery_tools(
                &workspace,
                self.parent_sess_store.conversation_pool().clone(),
            )
            .await?,
        )?;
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

/// Build a one-shot recovery prompt for the **main** agent when the
/// child recovery sub-agent is unavailable (sub-agent errored out or
/// is unsupported in this environment). The prompt embeds the last few
/// user inputs and assistant progress signals pulled directly from the
/// SQLite `messages` table — there is no longer a `conversation.jsonl`
/// file to point at, so the model is told to use the
/// `search_conversation` tool instead.
///
/// Returned string is intended to be re-injected as a fresh user
/// message ("continue the task") so the model resumes work without
/// the full historical context.
async fn fallback_recovery_input(parent_conversation_pool: &SqlitePool) -> Result<String> {
    let recent_user_inputs =
        ConversationData::recent_user_inputs(parent_conversation_pool, 3).await?;
    let (recent_assistant_sections, final_answer) =
        ConversationData::recent_assistant_sections(parent_conversation_pool, 3).await?;
    let anchor_section = recovery_user_inputs_section(recent_user_inputs);
    let assistant_section = recovery_assistant_section(recent_assistant_sections, final_answer);
    Ok(format!(
        "Continue the unfinished task.\n\n\
{anchor_section}{assistant_section}\
Recover only the minimum state needed to continue: current objective, \
latest completed work, current blocker or interruption reason, next \
concrete action, and important constraints or user preferences.\n\n\
The full conversation log is no longer stored on disk. Use the \
`search_conversation` tool (`mode='last_user_text'` for more recent \
user requests, `mode='last_assistant_text'` for assistant progress, \
`mode='raw_sql'` for keyword / time-range / type-filtered queries) to \
fetch additional history beyond the anchors above. Issue at most two \
targeted lookups before continuing — prefer user messages, assistant \
text, and reasoning/thinking. Avoid reading tool results unless you \
need exact command output, file content, or error details.\n\n\
Inspect README.md and docs/ only if they are needed to resolve missing \
objective, decisions, constraints, progress, or next action. Do not \
update README.md or docs/ during recovery unless the original task \
specifically requires it or the recovered durable state is clearly \
stale.\n\n\
After recovering the minimum working state, continue the original \
unfinished task. If recovery remains incomplete, continue with the \
safest next action and mention the uncertainty."
    ))
}

/// Build the investigation prompt for the **recovery sub-agent**. The
/// sub-agent is read-only and only answers three fixed questions
/// (latest task / progress / next action) — it must not perform the
/// task itself.
async fn recovery_agent_input(parent_conversation_pool: &SqlitePool) -> Result<String> {
    let recent_user_inputs =
        ConversationData::recent_user_inputs(parent_conversation_pool, 3).await?;
    let (recent_assistant_sections, final_answer) =
        ConversationData::recent_assistant_sections(parent_conversation_pool, 3).await?;
    let anchor_section = recovery_user_inputs_section(recent_user_inputs);
    let assistant_section = recovery_assistant_section(recent_assistant_sections, final_answer);
    Ok(format!(
        "Known conversation records between the agent and the user:\n\n\
# recent_user_inputs\n{anchor_section}\
# assistant_signals\n{assistant_section}\
The full conversation log is no longer stored on disk. If the anchors \
above are insufficient, query additional history using the \
`search_conversation` tool (`mode='last_user_text'`, \
`mode='last_assistant_text'`, or `mode='raw_sql'` for keyword / \
time-range / type-filtered SELECTs). Issue at most two targeted \
lookups — prefer user messages, assistant text, and \
reasoning/thinking. Avoid reading tool results unless you need exact \
command output, file content, or error details.\n\n\
Answer mainly from the anchors above; they are usually enough on \
their own. Investigate only: do not modify files, run commands, or \
perform the task; just answer these three questions:\n\
1. What was the user's latest task?\n\
2. What is the current progress and status of the task?\n\
3. What should be done next?"
    ))
}

fn recovery_user_inputs_section(data: Vec<ConversationData>) -> String {
    let mut inputs = vec![];
    for c in data {
        // `recent_user_inputs` only returns synthetic_by IS NULL rows, and
        // the messages are user-text-shaped; we still go through the
        // shared summarizer so multi-content user messages (text + image,
        // tool result wrappers, etc.) render correctly instead of
        // panicking on a missing `UserContent::Text` arm.
        let summary = message_user_content_summary(&c.message);
        if !summary.trim().is_empty() {
            inputs.push(summary);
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
    // Pre-existing logic. Notes:
    // - The previous version matched `Message::User { content }` against
    //   assistant messages, which can never succeed, so this section
    //   silently returned empty in practice. We now dispatch on
    //   `Message::Assistant` and use `message_user_content_summary`,
    //   which already strips empty entries and joins text + reasoning.
    let mut assistant_signals = vec![];
    for c in assistant_messages {
        let summary = message_user_content_summary(&c.message);
        if !summary.trim().is_empty() {
            assistant_signals.push(summary);
        }
    }
    let final_answer_text = match final_answer {
        None => String::new(),
        Some(c) => message_user_content_summary(&c.message),
    };
    let mut section = String::new();
    if !final_answer_text.trim().is_empty() {
        section.push_str("Most recent completed-task final answer, if still relevant:\n");
        section.push_str(final_answer_text.trim());
        section.push_str("\n\n");
    }
    if assistant_signals.is_empty() {
        return section;
    }

    section.push_str("Recent assistant progress signals, oldest to newest:\n");
    for (index, signal) in assistant_signals.iter().enumerate() {
        section.push_str(&format!(
            "{}. text: {}\n",
            index + 1,
            signal.replace('\n', " ")
        ));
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
