use crate::context::AgentContext;
use crate::database::crud::{common::open_sqlite_pool, session_store as session_store_crud};
use crate::database::model::{AppendConversationResult, ConversationRecord};
use crate::utils::AsPosixPath;
use anyhow::{Result, bail};
use chrono::Utc;
use rig_core::message::{Message, Text, UserContent};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;

const CONVERSATION_FILE: &str = "conversation.jsonl";

#[derive(Debug)]
struct SessionStoreInner {
    root: PathBuf,
    next_seq: u64,
    session_id: String,
    pool: SqlitePool,
}

#[derive(Debug, Clone)]
pub struct SessionStore {
    inner: Arc<Mutex<SessionStoreInner>>,
}

impl SessionStore {
    pub async fn create(root: PathBuf) -> Result<Self> {
        tokio::fs::create_dir_all(&root).await?;
        let next_seq = next_conversation_seq(&root.join(CONVERSATION_FILE)).await?;
        let session_id = session_id_from_root(&root);
        let pool = open_sqlite_pool(&root.join("session.sqlite")).await?;
        session_store_crud::create_schema(&pool).await?;
        Ok(Self {
            inner: Arc::new(Mutex::new(SessionStoreInner {
                root,
                next_seq,
                session_id,
                pool,
            })),
        })
    }

    pub async fn append_message(&self, message: &Message) -> Result<AppendConversationResult> {
        let mut inner = self.inner.lock().await;
        let seq = inner.next_seq;
        inner.next_seq += 1;
        let record = ConversationRecord {
            seq,
            ts: Utc::now(),
            message: message.clone(),
        };
        let conversation_path = inner.root.join(CONVERSATION_FILE);
        append_jsonl(&conversation_path, &record).await?;
        let history_message_id = session_store_crud::insert_history_message(
            &inner.pool,
            &inner.session_id,
            seq,
            record.ts,
            message,
        )
        .await?;
        Ok(AppendConversationResult {
            seq,
            history_message_id,
            conversation_path,
        })
    }

    pub async fn save_context(&self, context: &AgentContext) -> Result<()> {
        let updated_at = Utc::now();
        let (session_id, pool) = {
            let inner = self.inner.lock().await;
            (inner.session_id.clone(), inner.pool.clone())
        };
        let history_message_id =
            session_store_crud::latest_history_message_id(&pool, &session_id).await?;
        let mut agent_context = context.snapshot();
        agent_context
            .as_object_mut()
            .and_then(|obj| obj.remove("history"));
        if !agent_context.is_object() {
            bail!("AgentContext snapshot must be a JSON object");
        }
        let message_count =
            context.history().len().saturating_sub(1) + usize::from(context.prompt().is_some());

        let state = json!({
            "schema_version": 1,
            "updated_at": updated_at,
            "history_ref": {
                "message_count": message_count,
                "conversation_path": CONVERSATION_FILE,
                "history_message_id": history_message_id,
            },
            "agent_context": agent_context,
        });
        session_store_crud::insert_state_snapshot(
            &pool,
            &session_id,
            history_message_id,
            updated_at,
            &state,
        )
        .await?;
        Ok(())
    }

    pub async fn load_context(&self, max_facts: Option<usize>) -> Result<Option<AgentContext>> {
        let Some((mut agent_context, history_message_id)) =
            self.latest_agent_context_state().await?
        else {
            return Ok(None);
        };
        let history = self.history_messages_until(history_message_id).await?;
        agent_context["history"] = history;
        Ok(Some(AgentContext::from_snapshot(
            &agent_context,
            max_facts,
        )?))
    }

    pub async fn read_conversation_file(&self) -> Result<Option<String>> {
        self.read_file_if_exists(CONVERSATION_FILE).await
    }

    pub async fn conversation_path(&self) -> PathBuf {
        self.inner.lock().await.root.join(CONVERSATION_FILE)
    }

    pub async fn reset_from_user_message_index(
        &self,
        user_message_index: i64,
    ) -> Result<Option<String>> {
        let (session_id, pool) = {
            let inner = self.inner.lock().await;
            (inner.session_id.clone(), inner.pool.clone())
        };
        let Some(message) = session_store_crud::reset_from_user_message_index(
            &pool,
            &session_id,
            user_message_index,
        )
        .await?
        else {
            return Ok(None);
        };
        Ok(Some(user_message_text(&message)))
    }

    pub async fn root(&self) -> PathBuf {
        self.inner.lock().await.root.clone()
    }

    pub async fn last_conversation_seq(&self) -> u64 {
        self.inner.lock().await.next_seq.saturating_sub(1)
    }

    async fn latest_agent_context_state(&self) -> Result<Option<(Value, Option<i64>)>> {
        let (session_id, pool) = {
            let inner = self.inner.lock().await;
            (inner.session_id.clone(), inner.pool.clone())
        };
        let Some(snapshot) = session_store_crud::latest_state_snapshot(&pool, &session_id).await?
        else {
            return Ok(None);
        };
        let agent_context = snapshot
            .state
            .get("agent_context")
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("state snapshot is missing agent_context"))?;
        if !agent_context.is_object() {
            bail!("state snapshot agent_context must be an object");
        }
        Ok(Some((agent_context, snapshot.history_message_id)))
    }

    async fn history_messages_until(&self, history_message_id: Option<i64>) -> Result<Value> {
        let (session_id, pool) = {
            let inner = self.inner.lock().await;
            (inner.session_id.clone(), inner.pool.clone())
        };
        let history =
            session_store_crud::history_messages_until(&pool, &session_id, history_message_id)
                .await?;
        let history = history
            .into_iter()
            .map(|record| serde_json::to_value(record.message))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(Value::Array(history))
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

fn user_message_text(message: &Message) -> String {
    let Message::User { content } = message else {
        return String::new();
    };
    content
        .iter()
        .filter_map(|part| match part {
            UserContent::Text(Text { text }) => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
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

fn session_id_from_root(root: &Path) -> String {
    root.file_name()
        .map(|value| value.to_string_lossy().to_string())
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "session".to_string())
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

fn resolve_session_file(root: &Path, requested: &str) -> Result<PathBuf> {
    let requested = Path::new(requested.trim());
    if requested.is_absolute() {
        bail!("session store paths must be relative");
    }
    let normalized = requested.as_posix_path();
    if normalized.is_empty() || normalized.contains("..") || normalized.contains("./") {
        bail!("session store path must not traverse directories");
    }
    Ok(root.join(requested))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::message_text;
    use sqlx::Row;

    #[tokio::test]
    async fn appends_conversation_jsonl_with_sequence_numbers() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SessionStore::create(tmp.path().join("session"))
            .await
            .unwrap();
        let first = Message::user("hello");
        let second = Message::assistant("hi");
        let first_result = store.append_message(&first).await.unwrap();
        let second_result = store.append_message(&second).await.unwrap();
        assert_eq!(first_result.seq, 1);
        assert_eq!(second_result.seq, 2);
        assert!(first_result.history_message_id > 0);
        assert!(second_result.history_message_id > first_result.history_message_id);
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

        let pool = store.inner.lock().await.pool.clone();
        let rows = sqlx::query(
            "SELECT conversation_seq, role, message_json FROM history_messages ORDER BY id ASC",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].get::<i64, _>("conversation_seq"), 1);
        assert_eq!(rows[0].get::<String, _>("role"), "user");
        let stored_first: Message =
            serde_json::from_str(&rows[0].get::<String, _>("message_json")).unwrap();
        assert_eq!(
            serde_json::to_value(stored_first).unwrap(),
            serde_json::to_value(first).unwrap()
        );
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
        let input = rig_core::OneOrMany::one(rig_core::message::UserContent::text("hello"));
        ctx.add_user_message(input);
        store.append_message(&Message::user("hello")).await.unwrap();

        store.save_context(&ctx).await.unwrap();
        let pool = store.inner.lock().await.pool.clone();
        let snapshot_count: i64 = sqlx::query("SELECT COUNT(*) AS c FROM state_snapshots")
            .fetch_one(&pool)
            .await
            .unwrap()
            .get("c");
        assert_eq!(snapshot_count, 1);

        let restored = store.load_context(Some(40)).await.unwrap().unwrap();
        assert_eq!(restored.goal(), "goal");
        assert_eq!(restored.progress(), "progress");
        assert_eq!(restored.history().len(), 1);
        assert_eq!(message_text(restored.prompt().unwrap()), "hello");
    }

    #[tokio::test]
    async fn reset_from_user_message_index_deletes_history_and_later_state() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SessionStore::create(tmp.path().join("session"))
            .await
            .unwrap();
        let mut ctx = AgentContext::new("sys", "id", Vec::new(), Some(40));
        ctx.add_user_message(rig_core::OneOrMany::one(
            rig_core::message::UserContent::text("first"),
        ));
        store.append_message(&Message::user("first")).await.unwrap();
        ctx.push_message(Message::assistant("answer one"));
        store
            .append_message(&Message::assistant("answer one"))
            .await
            .unwrap();
        store.save_context(&ctx).await.unwrap();

        ctx.add_user_message(rig_core::OneOrMany::one(
            rig_core::message::UserContent::text("second"),
        ));
        store
            .append_message(&Message::user("second"))
            .await
            .unwrap();
        ctx.push_message(Message::assistant("answer two"));
        store
            .append_message(&Message::assistant("answer two"))
            .await
            .unwrap();
        store.save_context(&ctx).await.unwrap();

        let text = store
            .reset_from_user_message_index(2)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(text, "second");
        let pool = store.inner.lock().await.pool.clone();
        let history_count: i64 = sqlx::query("SELECT COUNT(*) AS c FROM history_messages")
            .fetch_one(&pool)
            .await
            .unwrap()
            .get("c");
        assert_eq!(history_count, 2);
        let snapshot_count: i64 = sqlx::query("SELECT COUNT(*) AS c FROM state_snapshots")
            .fetch_one(&pool)
            .await
            .unwrap()
            .get("c");
        assert_eq!(snapshot_count, 1);

        let restored = store.load_context(Some(40)).await.unwrap().unwrap();
        assert_eq!(restored.history().len(), 2);
        assert_eq!(message_text(restored.prompt().unwrap()), "answer one");
    }
}
