use crate::context::{AgentContext, ContextMessage};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;

const STATE_FILE: &str = "state.json";
const HISTORY_FILE: &str = "history.json";
const CONVERSATION_FILE: &str = "conversation.jsonl";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversationRecord {
    pub seq: u64,
    pub ts: DateTime<Utc>,
    pub role: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub tool_calls: Vec<Value>,
    #[serde(default)]
    pub tool_call_id: String,
    #[serde(default)]
    pub reasoning: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppendConversationResult {
    pub seq: u64,
    pub conversation_path: PathBuf,
}

#[derive(Debug)]
struct SessionStoreInner {
    root: PathBuf,
    next_seq: u64,
}

#[derive(Debug, Clone)]
pub struct SessionStore {
    inner: Arc<Mutex<SessionStoreInner>>,
}

impl SessionStore {
    pub async fn create(root: PathBuf) -> Result<Self> {
        tokio::fs::create_dir_all(&root).await?;
        let next_seq = next_conversation_seq(&root.join(CONVERSATION_FILE)).await?;
        Ok(Self {
            inner: Arc::new(Mutex::new(SessionStoreInner { root, next_seq })),
        })
    }

    pub async fn append_message(
        &self,
        message: &ContextMessage,
    ) -> Result<AppendConversationResult> {
        let mut inner = self.inner.lock().await;
        let seq = inner.next_seq;
        inner.next_seq += 1;
        let record = ConversationRecord {
            seq,
            ts: Utc::now(),
            role: message.role.clone(),
            content: message.content.clone(),
            tool_calls: message.tool_calls.clone(),
            tool_call_id: message.tool_call_id.clone(),
            reasoning: message.reasoning.clone(),
        };
        let conversation_path = inner.root.join(CONVERSATION_FILE);
        append_jsonl(&conversation_path, &record).await?;
        Ok(AppendConversationResult {
            seq,
            conversation_path,
        })
    }

    pub async fn save_context(&self, context: &AgentContext) -> Result<()> {
        let root = self.root().await;
        let updated_at = Utc::now();
        let last_seq = self.last_conversation_seq().await;
        let mut agent_context = context.snapshot();
        let history = agent_context
            .as_object_mut()
            .and_then(|obj| obj.remove("history"))
            .unwrap_or_else(|| json!([]));
        if !agent_context.is_object() {
            bail!("AgentContext snapshot must be a JSON object");
        }

        let state = json!({
            "schema_version": 1,
            "updated_at": updated_at,
            "history_ref": {
                "path": HISTORY_FILE,
                "message_count": history.as_array().map(|items| items.len()).unwrap_or(0),
                "conversation_path": CONVERSATION_FILE,
                "last_seq": last_seq,
            },
            "agent_context": agent_context,
        });
        let history_file = json!({
            "schema_version": 1,
            "updated_at": updated_at,
            "history": history,
        });
        write_json_pretty(&root.join(HISTORY_FILE), &history_file).await?;
        write_json_pretty(&root.join(STATE_FILE), &state).await?;
        Ok(())
    }

    pub async fn load_context(&self, max_facts: Option<usize>) -> Result<Option<AgentContext>> {
        let Some(state_text) = self.read_state_file().await? else {
            return Ok(None);
        };
        let state: Value =
            serde_json::from_str(&state_text).context("failed to parse state.json")?;
        let mut agent_context = state
            .get("agent_context")
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("state.json is missing agent_context"))?;
        if !agent_context.is_object() {
            bail!("state.json agent_context must be an object");
        }

        let history_path = state
            .get("history_ref")
            .and_then(|value| value.get("path"))
            .and_then(Value::as_str)
            .unwrap_or(HISTORY_FILE);
        let history_text = self
            .read_file_if_exists(history_path)
            .await?
            .ok_or_else(|| anyhow::anyhow!("history file referenced by state.json is missing"))?;
        let history_file: Value =
            serde_json::from_str(&history_text).context("failed to parse history.json")?;
        let history = if let Some(history) = history_file.get("history") {
            history.clone()
        } else if history_file.is_array() {
            history_file
        } else {
            bail!("history.json must contain a history array");
        };
        agent_context["history"] = history;
        Ok(Some(AgentContext::from_snapshot(
            &agent_context,
            max_facts,
        )?))
    }

    pub async fn read_state_file(&self) -> Result<Option<String>> {
        self.read_file_if_exists(STATE_FILE).await
    }

    pub async fn read_history_file(&self) -> Result<Option<String>> {
        self.read_file_if_exists(HISTORY_FILE).await
    }

    pub async fn read_conversation_file(&self) -> Result<Option<String>> {
        self.read_file_if_exists(CONVERSATION_FILE).await
    }

    pub async fn root(&self) -> PathBuf {
        self.inner.lock().await.root.clone()
    }

    pub async fn last_conversation_seq(&self) -> u64 {
        self.inner.lock().await.next_seq.saturating_sub(1)
    }

    async fn read_file_if_exists(&self, path: &str) -> Result<Option<String>> {
        let root = self.root().await;
        let path = resolve_session_file(&root, path)?;
        match tokio::fs::read_to_string(path).await {
            Ok(text) => Ok(Some(text)),
            Err(exc) if exc.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(exc) => Err(exc.into()),
        }
    }
}

async fn next_conversation_seq(path: &Path) -> Result<u64> {
    let text = match tokio::fs::read_to_string(path).await {
        Ok(text) => text,
        Err(exc) if exc.kind() == std::io::ErrorKind::NotFound => return Ok(1),
        Err(exc) => return Err(exc.into()),
    };
    let mut max_seq = 0;
    for line in text.lines() {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(seq) = value.get("seq").and_then(Value::as_u64) {
            max_seq = max_seq.max(seq);
        }
    }
    Ok(max_seq + 1)
}

async fn append_jsonl<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .await?;
    let mut line = serde_json::to_string(value)?;
    line.push('\n');
    file.write_all(line.as_bytes()).await?;
    file.flush().await?;
    Ok(())
}

async fn write_json_pretty(path: &Path, value: &Value) -> Result<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let text = serde_json::to_string_pretty(value)?;
    tokio::fs::write(path, text).await?;
    Ok(())
}

fn resolve_session_file(root: &Path, requested: &str) -> Result<PathBuf> {
    let requested = Path::new(requested.trim());
    if requested.is_absolute() {
        bail!("session store paths must be relative");
    }
    let normalized = requested.to_string_lossy().replace('\\', "/");
    if normalized.is_empty() || normalized.contains("..") || normalized.contains("./") {
        bail!("session store path must not traverse directories");
    }
    Ok(root.join(requested))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn appends_conversation_jsonl_with_sequence_numbers() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SessionStore::create(tmp.path().join("session"))
            .await
            .unwrap();
        let first = ContextMessage {
            role: "user".into(),
            content: "hello".into(),
            tool_calls: Vec::new(),
            tool_call_id: String::new(),
            reasoning: String::new(),
        };
        let second = ContextMessage {
            role: "assistant".into(),
            content: "hi".into(),
            tool_calls: Vec::new(),
            tool_call_id: String::new(),
            reasoning: "thinking".into(),
        };
        let first_result = store.append_message(&first).await.unwrap();
        let second_result = store.append_message(&second).await.unwrap();
        assert_eq!(first_result.seq, 1);
        assert_eq!(second_result.seq, 2);
        assert!(
            first_result
                .conversation_path
                .ends_with("conversation.jsonl")
        );

        let text = store.read_conversation_file().await.unwrap().unwrap();
        let seqs = text
            .lines()
            .map(|line| {
                serde_json::from_str::<Value>(line).unwrap()["seq"]
                    .as_u64()
                    .unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(seqs, vec![1, 2]);
    }

    #[tokio::test]
    async fn saves_state_and_history_then_restores_context() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SessionStore::create(tmp.path().join("session"))
            .await
            .unwrap();
        let mut ctx = AgentContext::new("sys", "id", vec!["rule".into()], Some(40));
        ctx.set_goal("goal");
        ctx.set_progress("progress");
        ctx.set_fact("fact", "value").unwrap();
        ctx.add_user_message("hello").unwrap();

        store.save_context(&ctx).await.unwrap();
        let state = store.read_state_file().await.unwrap().unwrap();
        assert!(state.contains("\"history_ref\""));
        assert!(!state.contains("\"history\": ["));

        let restored = store.load_context(Some(40)).await.unwrap().unwrap();
        assert_eq!(restored.goal(), "goal");
        assert_eq!(restored.progress(), "progress");
        assert_eq!(restored.snapshot()["history"].as_array().unwrap().len(), 1);
    }
}
