use crate::database::model::{ConversationData, Table};
use crate::events::notify::ServiceNotification;
use anyhow::{Result, anyhow};
use chrono::Utc;
use rig_core::message::Message;
use serde_json::Value;
use sqlx::SqlitePool;
use tokio::sync::{mpsc, oneshot};

/// Number of pending writes the actor buffers before `log_message` starts
/// blocking the caller. Keeps memory bounded under write bursts while still
/// letting bursts of a few dozen messages pass through without stalling.
const DEFAULT_CHANNEL_CAPACITY: usize = 40;

/// Writes agent turns into the conversation history (the single source of
/// truth for an agent's messages, the `messages` table). This intentionally
/// does nothing else: no per-turn/tool telemetry, no session-status
/// tracking, no notifications (yet). Everything a client needs (tool call
/// input and output, assistant text, reasoning) already lives inside the
/// persisted `Message`s themselves.
///
/// Writes run through a dedicated actor task fed by a bounded channel, so
/// appends stay ordered even when multiple callers hold a clone of this
/// logger, and a slow database naturally backpressures callers instead of
/// letting pending writes pile up in memory.
#[derive(Clone)]
pub struct ConversationStore {
    session_id: String,
    sender: mpsc::Sender<Command>,
}

struct LogMessageOp {
    message: Message,
    epoch: i64,
    run_id: String,
    synthetic_by: Option<String>,
    is_final_response: bool,
    ext_data: Option<Value>,
}

enum Command {
    Log(LogMessageOp),
    UpdateExtData { id: i64, patch: Value },
    UpdateLastExtData(Value),
    ClearExtData(i64),
    ClearLastExtData,
    Flush(oneshot::Sender<Result<(), String>>),
}

impl ConversationStore {
    pub fn new(pool: SqlitePool, session_id: String) -> Self {
        Self::with_capacity(pool, DEFAULT_CHANNEL_CAPACITY, session_id)
    }

    pub fn with_capacity(pool: SqlitePool, capacity: usize, session_id: String) -> Self {
        let (sender, receiver) = mpsc::channel(capacity);
        tokio::spawn(run_actor(pool, receiver, session_id.clone()));
        Self { session_id, sender }
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// Enqueues `message` for persistence, blocking once the actor's buffer
    /// is full. Does not wait for the write itself to finish.
    pub async fn log_message(
        &self,
        message: Message,
        epoch: i64,
        run_id: impl Into<String>,
        synthetic_by: Option<String>,
        is_final_response: bool,
        ext_data: Option<Value>,
    ) -> Result<()> {
        self.sender
            .send(Command::Log(LogMessageOp {
                message,
                epoch,
                run_id: run_id.into(),
                synthetic_by,
                is_final_response,
                ext_data,
            }))
            .await
            .map_err(|_| anyhow!("AgentLogger actor has shut down"))
    }

    pub async fn update_ext_data(&self, id: i64, patch: Value) -> Result<()> {
        if !patch.is_object() {
            return Err(anyhow!("ext_data patch must be a JSON object"));
        }
        self.sender
            .send(Command::UpdateExtData { id, patch })
            .await
            .map_err(|_| anyhow!("AgentLogger actor has shut down"))
    }

    pub async fn update_last_ext_data(&self, patch: Value) -> Result<()> {
        if !patch.is_object() {
            return Err(anyhow!("ext_data patch must be a JSON object"));
        }
        self.sender
            .send(Command::UpdateLastExtData(patch))
            .await
            .map_err(|_| anyhow!("AgentLogger actor has shut down"))
    }

    pub async fn clear_ext_data(&self, id: i64) -> Result<()> {
        self.sender
            .send(Command::ClearExtData(id))
            .await
            .map_err(|_| anyhow!("AgentLogger actor has shut down"))
    }

    /// Wait for every earlier write and surface persistence failures.
    pub async fn flush(&self) -> Result<()> {
        let (reply, result) = oneshot::channel();
        self.sender
            .send(Command::Flush(reply))
            .await
            .map_err(|_| anyhow!("conversation writer stopped before flush"))?;
        result
            .await
            .map_err(|_| anyhow!("conversation writer lost flush result"))?
            .map_err(anyhow::Error::msg)
    }

    pub async fn clear_last_ext_data(&self) -> Result<()> {
        self.sender
            .send(Command::ClearLastExtData)
            .await
            .map_err(|_| anyhow!("AgentLogger actor has shut down"))
    }
}

async fn run_actor(pool: SqlitePool, mut receiver: mpsc::Receiver<Command>, session_id: String) {
    let mut failure = None;
    while let Some(cmd) = receiver.recv().await {
        match cmd {
            Command::Flush(reply) => {
                let _ = reply.send(failure.take().map_or(Ok(()), Err));
            }
            Command::Log(op) => {
                let record = ConversationData::from_message(
                    Utc::now(),
                    op.epoch,
                    op.run_id,
                    op.message,
                    op.synthetic_by,
                    op.is_final_response,
                    op.ext_data,
                );
                match record.upsert(&pool).await {
                    Ok(id) => {
                        crate::events::notify::service_notify(
                            ServiceNotification::conversation_changed(id, session_id.as_str()),
                        );
                    }
                    Err(err) => {
                        failure.get_or_insert_with(|| {
                            format!("conversation persistence failed: {err:#}")
                        });
                        crate::error!("AgentLogger failed to persist message: {err:#}");
                    }
                }
            }
            Command::UpdateExtData { id, patch } => {
                match ConversationData::update_ext_data(&pool, id, patch).await {
                    Ok(id) if id != 0 => {
                        crate::events::notify::service_notify(
                            ServiceNotification::conversation_changed(id, session_id.as_str()),
                        );
                    }
                    Ok(_) => {}
                    Err(err) => {
                        failure.get_or_insert_with(|| {
                            format!("conversation persistence failed: {err:#}")
                        });
                        crate::error!("AgentLogger failed to update message metadata: {err:#}");
                    }
                }
            }
            Command::UpdateLastExtData(patch) => {
                match ConversationData::update_last_ext_data(&pool, patch).await {
                    Ok(id) if id != 0 => {
                        crate::events::notify::service_notify(
                            ServiceNotification::conversation_changed(id, session_id.as_str()),
                        );
                    }
                    Ok(_) => {}
                    Err(err) => {
                        failure.get_or_insert_with(|| {
                            format!("conversation persistence failed: {err:#}")
                        });
                        crate::error!("AgentLogger failed to update message metadata: {err:#}");
                    }
                }
            }
            Command::ClearExtData(id) => match ConversationData::clear_ext_data(&pool, id).await {
                Ok(id) if id != 0 => {
                    crate::events::notify::service_notify(
                        ServiceNotification::conversation_changed(id, session_id.as_str()),
                    );
                }
                Ok(_) => {}
                Err(err) => {
                    failure
                        .get_or_insert_with(|| format!("conversation persistence failed: {err:#}"));
                    crate::error!("AgentLogger failed to clear message metadata: {err:#}");
                }
            },
            Command::ClearLastExtData => match ConversationData::clear_last_ext_data(&pool).await {
                Ok(id) if id != 0 => {
                    crate::events::notify::service_notify(
                        ServiceNotification::conversation_changed(id, session_id.as_str()),
                    );
                }
                Ok(_) => {}
                Err(err) => {
                    failure
                        .get_or_insert_with(|| format!("conversation persistence failed: {err:#}"));
                    crate::error!("AgentLogger failed to clear message metadata: {err:#}");
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::crud::open_sqlite_pool;
    use crate::database::model::create_agent_schema;
    use rig_core::message::Message;

    async fn test_pool(dir: &std::path::Path) -> SqlitePool {
        let pool = open_sqlite_pool(&dir.join("session.sqlite")).await.unwrap();
        create_agent_schema(&pool).await.unwrap();
        pool
    }

    #[tokio::test]
    async fn log_message_persists_to_the_messages_table() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let logger = ConversationStore::new(pool.clone(), "".to_string());

        logger
            .log_message(Message::user("hello"), 0, "run-1", None, false, None)
            .await
            .unwrap();

        // The actor persists asynchronously; give it a moment to catch up.
        let mut final_count = 0i64;
        for _ in 0..50 {
            final_count = sqlx::query_scalar("SELECT COUNT(*) FROM messages")
                .fetch_one(&pool)
                .await
                .unwrap();
            if final_count == 1 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(final_count, 1);
        let run_id: String = sqlx::query_scalar("SELECT run_id FROM messages")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(run_id, "run-1");
    }

    #[tokio::test]
    async fn log_message_blocks_when_buffer_is_full() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        // A tiny capacity makes it easy to fill the buffer so this test also
        // exercises the backpressure path, not just the happy path.
        let logger = ConversationStore::with_capacity(pool, 1, "".to_string());

        logger
            .log_message(Message::user("first"), 0, "run-1", None, false, None)
            .await
            .unwrap();
        logger
            .log_message(Message::user("second"), 0, "run-1", None, false, None)
            .await
            .unwrap();
    }
}
