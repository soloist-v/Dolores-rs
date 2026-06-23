use crate::agent::AgentRunStatus;
use crate::tools::ToolInvocationContext;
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
    pub(super) session_db_path: String,
    pub(super) conversation_path: String,
}

pub(super) fn subagent_metadata_from_context(context: &ToolInvocationContext) -> Value {
    let child_id = child_id_for_tool_call(&context.run_id, &context.tool_call_id);
    let child_root = context.private_dir.join("subagents").join(&child_id);
    serde_json::json!({
        SUBAGENT_CHILD_ID_FIELD: child_id,
        SUBAGENT_SESSION_DB_PATH_FIELD: display_path(child_root.join("session.sqlite")),
        SUBAGENT_CONVERSATION_PATH_FIELD: display_path(child_root.join("conversation.jsonl")),
    })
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prepare_subagent_metadata_adds_child_log_refs() {
        let metadata = subagent_metadata_from_context(&ToolInvocationContext {
            tool_call_id: "call/2".to_string(),
            tool_name: "subagent".to_string(),
            run_id: "run:1".to_string(),
            workspace_root: ".".into(),
            private_dir: PathBuf::from("D:/session/private"),
            recorder: None,
        });
        assert_eq!(metadata["child_id"], json!("subagent-run-1-call-2"));
        assert!(
            metadata["session_db_path"]
                .as_str()
                .unwrap()
                .ends_with("subagent-run-1-call-2/session.sqlite")
        );
        assert!(
            metadata["conversation_path"]
                .as_str()
                .unwrap()
                .ends_with("subagent-run-1-call-2/conversation.jsonl")
        );
    }
}
