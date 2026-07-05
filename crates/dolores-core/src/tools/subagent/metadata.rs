use crate::agent::AgentRunStatus;
use crate::utils::AsPosixPath;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use uuid::Uuid;

const SUBAGENT_CHILD_ID_FIELD: &str = "child_id";
const SUBAGENT_SESSION_DB_PATH_FIELD: &str = "session_db_path";
const SUBAGENT_CONVERSATION_PATH_FIELD: &str = "conversation_path";

#[derive(Debug, Deserialize)]
pub(super) struct SubAgentRequest {
    pub(super) task: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct SubAgentToolResult {
    pub(super) child_id: String,
    pub(super) status: AgentRunStatus,
    pub(super) task: String,
    pub(super) final_answer: String,
}

pub(super) fn child_id_from_metadata(metadata: &Value) -> Option<String> {
    metadata
        .get(SUBAGENT_CHILD_ID_FIELD)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

pub(super) fn session_db_path_from_metadata(metadata: &Value) -> Option<PathBuf> {
    metadata
        .get(SUBAGENT_SESSION_DB_PATH_FIELD)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

pub(super) fn conversation_path_from_metadata(metadata: &Value) -> Option<PathBuf> {
    metadata
        .get(SUBAGENT_CONVERSATION_PATH_FIELD)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

pub(super) fn display_path(path: PathBuf) -> String {
    path.as_posix_path()
}

fn child_id_for_tool_call(run_id: &str, tool_call_id: &str) -> String {
    format!(
        "subagent-{}-{}",
        slug_component(run_id),
        slug_component(tool_call_id)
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
        Uuid::new_v4().simple().to_string()
    } else {
        out.chars().take(80).collect()
    }
}

pub(super) fn summarize_task(task: &str) -> String {
    let mut summary = task.trim().chars().take(240).collect::<String>();
    if task.trim().chars().count() > 240 {
        summary.push_str("...");
    }
    summary
}
