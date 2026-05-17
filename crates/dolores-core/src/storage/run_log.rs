use super::SessionMetadata;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use std::collections::HashMap;
use tokio::sync::{mpsc, oneshot};

#[derive(Debug)]
enum Op {
    StartSession {
        session_id: String,
        initial_user_text: String,
        private_dir_id: String,
        root_generation_id: i64,
    },
    EndSession {
        session_id: String,
        status: String,
    },
    Event {
        session_id: String,
        run_id: String,
        phase: String,
        generation_id: i64,
        reboot_depth: i64,
        event_type: String,
        turn: Option<i64>,
        payload: Value,
    },
    StreamChunk(StreamChunkEvent),
    Flush(oneshot::Sender<()>),
}

#[derive(Clone, Debug)]
pub struct RunLog {
    pool: SqlitePool,
    sender: mpsc::UnboundedSender<Op>,
}

#[derive(Debug, Clone)]
pub struct EventRecord {
    pub session_id: String,
    pub run_id: String,
    pub event_type: String,
    pub turn: Option<i64>,
    pub generation_id: i64,
    pub reboot_depth: i64,
    pub phase: String,
    pub payload: Value,
}

#[derive(Debug, Clone)]
pub struct StreamChunkEvent {
    pub session_id: String,
    pub run_id: String,
    pub kind: String,
    pub content: String,
    pub turn: Option<i64>,
    pub generation_id: i64,
    pub reboot_depth: i64,
    pub phase: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub name: String,
    pub workspace_path: String,
    pub workspace_kind: String,
    pub session_dir: String,
    pub created_at: String,
    pub updated_at: String,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub status: String,
    pub initial_user_text: String,
    pub last_message_preview: String,
    pub metadata: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatItemRecord {
    pub id: i64,
    pub session_id: String,
    pub run_id: String,
    pub item_seq: i64,
    pub source_event_id: Option<i64>,
    pub ts: String,
    pub kind: String,
    pub role: Option<String>,
    pub turn: Option<i64>,
    pub generation_id: i64,
    pub reboot_depth: i64,
    pub phase: String,
    pub content: String,
    pub status: String,
    pub tool_call_id: Option<String>,
    pub tool_call_db_id: Option<i64>,
    pub stream_kind: Option<String>,
    pub metadata: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCallRecord {
    pub id: i64,
    pub session_id: String,
    pub run_id: String,
    pub item_id: i64,
    pub tool_call_id: String,
    pub start_event_id: i64,
    pub result_event_id: Option<i64>,
    pub turn: Option<i64>,
    pub tool_name: String,
    pub args: Value,
    pub result_text: Option<String>,
    pub status: String,
    pub started_at: String,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamChunkRecord {
    pub id: i64,
    pub item_id: i64,
    pub session_id: String,
    pub run_id: String,
    pub source_event_id: i64,
    pub chunk_seq: i64,
    pub ts: String,
    pub kind: String,
    pub content: String,
}

impl RunLog {
    pub async fn init(sqlite_path: &std::path::Path) -> Result<Self> {
        if let Some(parent) = sqlite_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(sqlite_path)
                    .create_if_missing(true),
            )
            .await?;
        create_schema(&pool).await?;
        let (sender, receiver) = mpsc::unbounded_channel();
        tokio::spawn(writer_loop(pool.clone(), receiver));
        Ok(Self { pool, sender })
    }

    pub fn start_session(
        &self,
        session_id: impl Into<String>,
        initial_user_text: impl Into<String>,
        private_dir_id: impl Into<String>,
        root_generation_id: i64,
    ) {
        let _ = self.sender.send(Op::StartSession {
            session_id: session_id.into(),
            initial_user_text: initial_user_text.into(),
            private_dir_id: private_dir_id.into(),
            root_generation_id,
        });
    }

    pub fn end_session(&self, session_id: &str, status: &str) {
        let _ = self.sender.send(Op::EndSession {
            session_id: session_id.to_string(),
            status: status.to_string(),
        });
    }

    pub fn event(&self, record: EventRecord) {
        let _ = self.sender.send(Op::Event {
            session_id: record.session_id,
            run_id: record.run_id,
            phase: record.phase,
            generation_id: record.generation_id,
            reboot_depth: record.reboot_depth,
            event_type: record.event_type,
            turn: record.turn,
            payload: record.payload,
        });
    }

    pub fn stream_chunk(&self, event: StreamChunkEvent) {
        if event.content.is_empty() {
            return;
        }
        let _ = self.sender.send(Op::StreamChunk(event));
    }

    pub async fn flush(&self) {
        let (tx, rx) = oneshot::channel();
        let _ = self.sender.send(Op::Flush(tx));
        let _ = rx.await;
    }

    pub async fn ping(&self) -> Result<()> {
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        Ok(())
    }

    pub async fn list_sessions(&self) -> Result<Vec<SessionSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT id, name, workspace_path, workspace_kind, session_dir, created_at, updated_at,
                   started_at, ended_at, status, initial_user_text, last_message_preview,
                   metadata_json
            FROM sessions
            ORDER BY updated_at DESC, created_at DESC
            "#,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(session_summary_from_row).collect())
    }

    pub async fn get_session(&self, session_id: &str) -> Result<Option<SessionSummary>> {
        let row = sqlx::query(
            r#"
            SELECT id, name, workspace_path, workspace_kind, session_dir, created_at, updated_at,
                   started_at, ended_at, status, initial_user_text, last_message_preview,
                   metadata_json
            FROM sessions
            WHERE id = ?
            "#,
        )
        .bind(session_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(session_summary_from_row))
    }

    pub async fn upsert_session_metadata(&self, metadata: SessionMetadata) -> Result<()> {
        let now: DateTime<Utc> = Utc::now();
        sqlx::query(
            r#"
            INSERT INTO sessions
                (id, name, workspace_path, workspace_kind, session_dir, created_at, updated_at,
                 started_at, status, initial_user_text, private_dir_id, root_generation_id,
                 last_message_preview, metadata_json)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, '', '', 0, '', ?)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                workspace_path = excluded.workspace_path,
                workspace_kind = excluded.workspace_kind,
                session_dir = excluded.session_dir,
                updated_at = excluded.updated_at,
                status = excluded.status,
                metadata_json = excluded.metadata_json
            "#,
        )
        .bind(metadata.id)
        .bind(metadata.name)
        .bind(metadata.workspace_path)
        .bind(metadata.workspace_kind)
        .bind(metadata.session_dir)
        .bind(now.to_rfc3339())
        .bind(now.to_rfc3339())
        .bind(now.to_rfc3339())
        .bind(metadata.status)
        .bind(metadata.metadata_json)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn load_chat_timeline(
        &self,
        session_id: &str,
        after_seq: Option<i64>,
        limit: i64,
    ) -> Result<Vec<ChatItemRecord>> {
        let rows = sqlx::query(
            r#"
            SELECT chat_items.id, chat_items.session_id, chat_items.run_id, chat_items.item_seq,
                   chat_items.source_event_id, chat_items.ts, chat_items.kind, chat_items.role,
                   chat_items.turn, chat_items.generation_id, chat_items.reboot_depth,
                   chat_items.phase, chat_items.content, chat_items.status,
                   chat_items.tool_call_id, tool_calls.id AS tool_call_db_id,
                   chat_items.stream_kind, chat_items.metadata_json
            FROM chat_items
            LEFT JOIN tool_calls ON tool_calls.item_id = chat_items.id
            WHERE chat_items.session_id = ? AND chat_items.item_seq > ?
            ORDER BY chat_items.item_seq ASC
            LIMIT ?
            "#,
        )
        .bind(session_id)
        .bind(after_seq.unwrap_or(0))
        .bind(limit.max(1))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(chat_item_from_row).collect())
    }

    pub async fn load_tool_call(&self, tool_call_id: i64) -> Result<Option<ToolCallRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, session_id, run_id, item_id, tool_call_id, start_event_id, result_event_id,
                   turn, tool_name, args_json, result_text, status, started_at, finished_at
            FROM tool_calls WHERE id = ?
            "#,
        )
        .bind(tool_call_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(tool_call_from_row))
    }

    pub async fn load_stream_chunks(
        &self,
        item_id: i64,
        after_chunk_seq: Option<i64>,
    ) -> Result<Vec<StreamChunkRecord>> {
        let rows = sqlx::query(
            r#"
            SELECT id, item_id, session_id, run_id, source_event_id, chunk_seq, ts, kind, content
            FROM stream_chunks
            WHERE item_id = ? AND chunk_seq > ?
            ORDER BY chunk_seq ASC
            "#,
        )
        .bind(item_id)
        .bind(after_chunk_seq.unwrap_or(0))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| StreamChunkRecord {
                id: row.get("id"),
                item_id: row.get("item_id"),
                session_id: row.get("session_id"),
                run_id: row.get("run_id"),
                source_event_id: row.get("source_event_id"),
                chunk_seq: row.get("chunk_seq"),
                ts: row.get("ts"),
                kind: row.get("kind"),
                content: row.get("content"),
            })
            .collect())
    }
}

async fn create_schema(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS sessions (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL DEFAULT '',
            workspace_path TEXT NOT NULL DEFAULT '',
            workspace_kind TEXT NOT NULL DEFAULT 'managed',
            session_dir TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL DEFAULT '',
            updated_at TEXT NOT NULL DEFAULT '',
            started_at TEXT NOT NULL,
            ended_at TEXT,
            status TEXT NOT NULL,
            initial_user_text TEXT NOT NULL,
            private_dir_id TEXT NOT NULL,
            root_generation_id INTEGER NOT NULL,
            last_message_preview TEXT NOT NULL DEFAULT '',
            metadata_json TEXT
        );
        "#,
    )
    .execute(pool)
    .await?;
    add_session_metadata_columns(pool).await?;
    rebuild_legacy_log_tables(pool).await?;
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS events (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL,
            run_id TEXT NOT NULL,
            event_seq INTEGER NOT NULL,
            ts TEXT NOT NULL,
            phase TEXT NOT NULL,
            generation_id INTEGER NOT NULL,
            reboot_depth INTEGER NOT NULL,
            event_type TEXT NOT NULL,
            turn INTEGER,
            payload_json TEXT NOT NULL,
            FOREIGN KEY(session_id) REFERENCES sessions(id) ON DELETE CASCADE
        );
        "#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS chat_items (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL,
            run_id TEXT NOT NULL,
            item_seq INTEGER NOT NULL,
            source_event_id INTEGER,
            ts TEXT NOT NULL,
            kind TEXT NOT NULL,
            role TEXT,
            turn INTEGER,
            generation_id INTEGER NOT NULL,
            reboot_depth INTEGER NOT NULL,
            phase TEXT NOT NULL,
            content TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL,
            tool_call_id TEXT,
            stream_kind TEXT,
            metadata_json TEXT NOT NULL DEFAULT '{}',
            FOREIGN KEY(session_id) REFERENCES sessions(id) ON DELETE CASCADE,
            FOREIGN KEY(source_event_id) REFERENCES events(id) ON DELETE SET NULL
        );
        "#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS stream_chunks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            item_id INTEGER NOT NULL,
            session_id TEXT NOT NULL,
            run_id TEXT NOT NULL,
            source_event_id INTEGER NOT NULL,
            chunk_seq INTEGER NOT NULL,
            ts TEXT NOT NULL,
            kind TEXT NOT NULL,
            content TEXT NOT NULL,
            FOREIGN KEY(item_id) REFERENCES chat_items(id) ON DELETE CASCADE,
            FOREIGN KEY(session_id) REFERENCES sessions(id) ON DELETE CASCADE,
            FOREIGN KEY(source_event_id) REFERENCES events(id) ON DELETE CASCADE
        );
        "#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS tool_calls (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL,
            run_id TEXT NOT NULL,
            item_id INTEGER NOT NULL,
            tool_call_id TEXT NOT NULL,
            start_event_id INTEGER NOT NULL,
            result_event_id INTEGER,
            turn INTEGER,
            tool_name TEXT NOT NULL,
            args_json TEXT NOT NULL,
            result_text TEXT,
            status TEXT NOT NULL,
            started_at TEXT NOT NULL,
            finished_at TEXT,
            FOREIGN KEY(item_id) REFERENCES chat_items(id) ON DELETE CASCADE,
            FOREIGN KEY(session_id) REFERENCES sessions(id) ON DELETE CASCADE,
            FOREIGN KEY(start_event_id) REFERENCES events(id) ON DELETE CASCADE,
            FOREIGN KEY(result_event_id) REFERENCES events(id) ON DELETE SET NULL
        );
        "#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_events_session_seq ON events(session_id, event_seq);",
    )
    .execute(pool)
    .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_events_session_run ON events(session_id, run_id);")
        .execute(pool)
        .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_events_event_type ON events(event_type);")
        .execute(pool)
        .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_sessions_status ON sessions(status);")
        .execute(pool)
        .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_chat_items_session_seq ON chat_items(session_id, item_seq);",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_chat_items_session_run ON chat_items(session_id, run_id);",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_stream_chunks_item_seq ON stream_chunks(item_id, chunk_seq);",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_tool_calls_session_call ON tool_calls(session_id, tool_call_id);",
    )
    .execute(pool)
    .await?;
    Ok(())
}

async fn add_session_metadata_columns(pool: &SqlitePool) -> Result<()> {
    let columns = [
        ("name", "TEXT NOT NULL DEFAULT ''"),
        ("workspace_path", "TEXT NOT NULL DEFAULT ''"),
        ("workspace_kind", "TEXT NOT NULL DEFAULT 'managed'"),
        ("session_dir", "TEXT NOT NULL DEFAULT ''"),
        ("created_at", "TEXT NOT NULL DEFAULT ''"),
        ("updated_at", "TEXT NOT NULL DEFAULT ''"),
        ("last_message_preview", "TEXT NOT NULL DEFAULT ''"),
    ];
    for (name, ty) in columns {
        let exists = sqlx::query("PRAGMA table_info(sessions)")
            .fetch_all(pool)
            .await?
            .iter()
            .any(|row| row.get::<String, _>("name") == name);
        if !exists {
            sqlx::query(&format!("ALTER TABLE sessions ADD COLUMN {name} {ty}"))
                .execute(pool)
                .await?;
        }
    }
    let now: DateTime<Utc> = Utc::now();
    let now = now.to_rfc3339();
    sqlx::query("UPDATE sessions SET created_at = started_at WHERE created_at = ''")
        .execute(pool)
        .await?;
    sqlx::query(
        "UPDATE sessions SET updated_at = COALESCE(ended_at, started_at, ?) WHERE updated_at = ''",
    )
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

async fn rebuild_legacy_log_tables(pool: &SqlitePool) -> Result<()> {
    let events_exists = table_exists(pool, "events").await?;
    if events_exists && !column_exists(pool, "events", "run_id").await? {
        for table in ["tool_calls", "stream_chunks", "chat_items", "events"] {
            sqlx::query(&format!("DROP TABLE IF EXISTS {table}"))
                .execute(pool)
                .await?;
        }
    }
    Ok(())
}

async fn table_exists(pool: &SqlitePool, table: &str) -> Result<bool> {
    let row =
        sqlx::query("SELECT COUNT(*) AS c FROM sqlite_master WHERE type = 'table' AND name = ?")
            .bind(table)
            .fetch_one(pool)
            .await?;
    Ok(row.get::<i64, _>("c") > 0)
}

async fn column_exists(pool: &SqlitePool, table: &str, column: &str) -> Result<bool> {
    let rows = sqlx::query(&format!("PRAGMA table_info({table})"))
        .fetch_all(pool)
        .await?;
    Ok(rows
        .iter()
        .any(|row| row.get::<String, _>("name") == column))
}

async fn writer_loop(pool: SqlitePool, mut receiver: mpsc::UnboundedReceiver<Op>) {
    let mut event_seqs: HashMap<String, i64> = HashMap::new();
    let mut item_seqs: HashMap<String, i64> = HashMap::new();
    let mut stream_items: HashMap<StreamItemKey, i64> = HashMap::new();
    while let Some(op) = receiver.recv().await {
        match op {
            Op::StartSession {
                session_id,
                initial_user_text,
                private_dir_id,
                root_generation_id,
            } => {
                event_seqs.remove(&session_id);
                item_seqs.remove(&session_id);
                stream_items.retain(|key, _| key.session_id != session_id);
                let now: DateTime<Utc> = Utc::now();
                let _ = sqlx::query(
                    r#"
                    INSERT INTO sessions
                        (id, created_at, updated_at, started_at, status, initial_user_text,
                         private_dir_id, root_generation_id, last_message_preview, metadata_json)
                    VALUES (?, ?, ?, ?, 'running', ?, ?, ?, ?, '{}')
                    ON CONFLICT(id) DO UPDATE SET
                        updated_at = excluded.updated_at,
                        started_at = excluded.started_at,
                        ended_at = NULL,
                        status = 'running',
                        initial_user_text = excluded.initial_user_text,
                        private_dir_id = excluded.private_dir_id,
                        root_generation_id = excluded.root_generation_id,
                        last_message_preview = excluded.last_message_preview
                    "#,
                )
                .bind(&session_id)
                .bind(now.to_rfc3339())
                .bind(now.to_rfc3339())
                .bind(now.to_rfc3339())
                .bind(&initial_user_text)
                .bind(private_dir_id)
                .bind(root_generation_id)
                .bind(initial_user_text.clone())
                .execute(&pool)
                .await;
            }
            Op::EndSession { session_id, status } => {
                stream_items.retain(|key, _| key.session_id != session_id);
                let now: DateTime<Utc> = Utc::now();
                let _ = sqlx::query(
                    "UPDATE sessions SET ended_at = ?, updated_at = ?, status = ? WHERE id = ?",
                )
                .bind(now.to_rfc3339())
                .bind(now.to_rfc3339())
                .bind(status)
                .bind(session_id)
                .execute(&pool)
                .await;
            }
            Op::Event {
                session_id,
                run_id,
                phase,
                generation_id,
                reboot_depth,
                event_type,
                turn,
                payload,
            } => {
                let Some(event_id) = insert_event(
                    &pool,
                    &mut event_seqs,
                    NewEvent {
                        session_id: &session_id,
                        run_id: &run_id,
                        phase: &phase,
                        generation_id,
                        reboot_depth,
                        event_type: &event_type,
                        turn,
                        payload: &payload,
                    },
                )
                .await
                else {
                    continue;
                };
                mirror_event_to_read_model(
                    &pool,
                    &mut item_seqs,
                    &mut stream_items,
                    MirrorEvent {
                        source_event_id: event_id,
                        session_id,
                        run_id,
                        phase,
                        generation_id,
                        reboot_depth,
                        event_type,
                        turn,
                        payload,
                    },
                )
                .await;
            }
            Op::StreamChunk(event) => {
                let _ = append_stream_chunk(
                    &pool,
                    &mut event_seqs,
                    &mut item_seqs,
                    &mut stream_items,
                    event,
                )
                .await;
            }
            Op::Flush(done) => {
                let _ = done.send(());
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct StreamItemKey {
    session_id: String,
    run_id: String,
    turn: Option<i64>,
    kind: String,
}

struct MirrorEvent {
    source_event_id: i64,
    session_id: String,
    run_id: String,
    phase: String,
    generation_id: i64,
    reboot_depth: i64,
    event_type: String,
    turn: Option<i64>,
    payload: Value,
}

async fn mirror_event_to_read_model(
    pool: &SqlitePool,
    item_seqs: &mut HashMap<String, i64>,
    stream_items: &mut HashMap<StreamItemKey, i64>,
    event: MirrorEvent,
) {
    match event.event_type.as_str() {
        "user_message" => {
            let text = event
                .payload
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let now: DateTime<Utc> = Utc::now();
            let _ = sqlx::query(
                "UPDATE sessions SET last_message_preview = ?, updated_at = ? WHERE id = ?",
            )
            .bind(text.chars().take(240).collect::<String>())
            .bind(now.to_rfc3339())
            .bind(&event.session_id)
            .execute(pool)
            .await;
            let _ = insert_chat_item(
                pool,
                item_seqs,
                NewChatItem {
                    session_id: &event.session_id,
                    run_id: &event.run_id,
                    source_event_id: Some(event.source_event_id),
                    kind: "message",
                    role: Some("user"),
                    turn: event.turn,
                    generation_id: event.generation_id,
                    reboot_depth: event.reboot_depth,
                    phase: &event.phase,
                    content: &text,
                    status: "complete",
                    tool_call_id: None,
                    stream_kind: None,
                    metadata: &Value::Null,
                },
            )
            .await;
        }
        "model_response" => {
            let assistant = event
                .payload
                .get("assistant_text")
                .and_then(Value::as_str)
                .unwrap_or("");
            let reasoning = event
                .payload
                .get("reasoning")
                .and_then(Value::as_str)
                .unwrap_or("");
            if !reasoning.trim().is_empty() {
                complete_stream_or_insert(
                    pool,
                    item_seqs,
                    stream_items,
                    &event,
                    "reasoning",
                    reasoning,
                )
                .await;
            }
            if !assistant.trim().is_empty() {
                complete_stream_or_insert(
                    pool,
                    item_seqs,
                    stream_items,
                    &event,
                    "assistant",
                    assistant,
                )
                .await;
            }
        }
        "tool_start" => {
            let tool_call_id = event
                .payload
                .get("tool_call_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let tool_name = event
                .payload
                .get("tool_name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let args = event
                .payload
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            let item_id = insert_chat_item(
                pool,
                item_seqs,
                NewChatItem {
                    session_id: &event.session_id,
                    run_id: &event.run_id,
                    source_event_id: Some(event.source_event_id),
                    kind: "tool",
                    role: None,
                    turn: event.turn,
                    generation_id: event.generation_id,
                    reboot_depth: event.reboot_depth,
                    phase: &event.phase,
                    content: &tool_name,
                    status: "running",
                    tool_call_id: Some(&tool_call_id),
                    stream_kind: None,
                    metadata: &event.payload,
                },
            )
            .await;
            if let Some(item_id) = item_id {
                let now: DateTime<Utc> = Utc::now();
                let args_json = serde_json::to_string(&args).unwrap_or_else(|_| "{}".into());
                let _ = sqlx::query(
                    "INSERT INTO tool_calls (session_id, run_id, item_id, tool_call_id, start_event_id, turn, tool_name, args_json, status, started_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'running', ?)",
                )
                .bind(&event.session_id)
                .bind(&event.run_id)
                .bind(item_id)
                .bind(tool_call_id)
                .bind(event.source_event_id)
                .bind(event.turn)
                .bind(tool_name)
                .bind(args_json)
                .bind(now.to_rfc3339())
                .execute(pool)
                .await;
            }
        }
        "tool_result" => {
            let tool_call_id = event
                .payload
                .get("tool_call_id")
                .and_then(Value::as_str)
                .unwrap_or("");
            let tool_name = event
                .payload
                .get("tool_name")
                .and_then(Value::as_str)
                .unwrap_or("");
            let ok = event
                .payload
                .get("ok")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let result = event
                .payload
                .get("result")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            finish_tool_call(
                pool,
                &event.session_id,
                tool_call_id,
                tool_name,
                ok,
                &result,
                event.source_event_id,
            )
            .await;
        }
        _ => {}
    }
}

async fn complete_stream_or_insert(
    pool: &SqlitePool,
    item_seqs: &mut HashMap<String, i64>,
    stream_items: &mut HashMap<StreamItemKey, i64>,
    event: &MirrorEvent,
    stream_kind: &str,
    content: &str,
) {
    let key = StreamItemKey {
        session_id: event.session_id.clone(),
        run_id: event.run_id.clone(),
        turn: event.turn,
        kind: stream_kind.to_string(),
    };
    if let Some(item_id) = stream_items.remove(&key) {
        let _ = sqlx::query(
            "UPDATE chat_items SET content = ?, status = 'complete', source_event_id = COALESCE(source_event_id, ?), turn = COALESCE(turn, ?), generation_id = ?, reboot_depth = ?, phase = ?, metadata_json = ? WHERE id = ?",
        )
        .bind(content)
        .bind(event.source_event_id)
        .bind(event.turn)
        .bind(event.generation_id)
        .bind(event.reboot_depth)
        .bind(&event.phase)
        .bind(serde_json::to_string(&event.payload).unwrap_or_else(|_| "{}".into()))
        .bind(item_id)
        .execute(pool)
        .await;
        return;
    }
    let role = if stream_kind == "assistant" {
        Some("assistant")
    } else {
        None
    };
    let _ = insert_chat_item(
        pool,
        item_seqs,
        NewChatItem {
            session_id: &event.session_id,
            run_id: &event.run_id,
            source_event_id: Some(event.source_event_id),
            kind: stream_kind,
            role,
            turn: event.turn,
            generation_id: event.generation_id,
            reboot_depth: event.reboot_depth,
            phase: &event.phase,
            content,
            status: "complete",
            tool_call_id: None,
            stream_kind: Some(stream_kind),
            metadata: &event.payload,
        },
    )
    .await;
}

async fn append_stream_chunk(
    pool: &SqlitePool,
    event_seqs: &mut HashMap<String, i64>,
    item_seqs: &mut HashMap<String, i64>,
    stream_items: &mut HashMap<StreamItemKey, i64>,
    event: StreamChunkEvent,
) -> Result<()> {
    let event_type = match event.kind.as_str() {
        "assistant" => "assistant_delta",
        _ => "reasoning_delta",
    };
    let payload = serde_json::json!({
        "turn": event.turn,
        "kind": event.kind,
        "delta": event.content,
    });
    let Some(source_event_id) = insert_event(
        pool,
        event_seqs,
        NewEvent {
            session_id: &event.session_id,
            run_id: &event.run_id,
            phase: &event.phase,
            generation_id: event.generation_id,
            reboot_depth: event.reboot_depth,
            event_type,
            turn: event.turn,
            payload: &payload,
        },
    )
    .await
    else {
        return Ok(());
    };
    let key = StreamItemKey {
        session_id: event.session_id.clone(),
        run_id: event.run_id.clone(),
        turn: event.turn,
        kind: event.kind.clone(),
    };
    let item_id = if let Some(item_id) = stream_items.get(&key).copied() {
        item_id
    } else {
        let role = if event.kind == "assistant" {
            Some("assistant")
        } else {
            None
        };
        let item_id = insert_chat_item(
            pool,
            item_seqs,
            NewChatItem {
                session_id: &event.session_id,
                run_id: &event.run_id,
                source_event_id: Some(source_event_id),
                kind: &event.kind,
                role,
                turn: event.turn,
                generation_id: event.generation_id,
                reboot_depth: event.reboot_depth,
                phase: &event.phase,
                content: "",
                status: "streaming",
                tool_call_id: None,
                stream_kind: Some(&event.kind),
                metadata: &Value::Null,
            },
        )
        .await
        .unwrap_or_default();
        stream_items.insert(key, item_id);
        item_id
    };
    let chunk_seq = next_chunk_seq(pool, item_id).await;
    let now: DateTime<Utc> = Utc::now();
    sqlx::query(
        "INSERT INTO stream_chunks (item_id, session_id, run_id, source_event_id, chunk_seq, ts, kind, content) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(item_id)
    .bind(&event.session_id)
    .bind(&event.run_id)
    .bind(source_event_id)
    .bind(chunk_seq)
    .bind(now.to_rfc3339())
    .bind(&event.kind)
    .bind(&event.content)
    .execute(pool)
    .await?;
    sqlx::query("UPDATE chat_items SET content = content || ? WHERE id = ?")
        .bind(&event.content)
        .bind(item_id)
        .execute(pool)
        .await?;
    Ok(())
}

struct NewChatItem<'a> {
    session_id: &'a str,
    run_id: &'a str,
    source_event_id: Option<i64>,
    kind: &'a str,
    role: Option<&'a str>,
    turn: Option<i64>,
    generation_id: i64,
    reboot_depth: i64,
    phase: &'a str,
    content: &'a str,
    status: &'a str,
    tool_call_id: Option<&'a str>,
    stream_kind: Option<&'a str>,
    metadata: &'a Value,
}

async fn insert_chat_item(
    pool: &SqlitePool,
    item_seqs: &mut HashMap<String, i64>,
    item: NewChatItem<'_>,
) -> Option<i64> {
    let item_seq = next_item_seq(pool, item_seqs, item.session_id).await;
    let now: DateTime<Utc> = Utc::now();
    let metadata_json = if item.metadata.is_null() {
        "{}".to_string()
    } else {
        serde_json::to_string(item.metadata).unwrap_or_else(|_| "{}".into())
    };
    let result = sqlx::query(
        r#"
        INSERT INTO chat_items
        (session_id, run_id, item_seq, source_event_id, ts, kind, role, turn, generation_id, reboot_depth, phase,
         content, status, tool_call_id, stream_kind, metadata_json)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(item.session_id)
    .bind(item.run_id)
    .bind(item_seq)
    .bind(item.source_event_id)
    .bind(now.to_rfc3339())
    .bind(item.kind)
    .bind(item.role)
    .bind(item.turn)
    .bind(item.generation_id)
    .bind(item.reboot_depth)
    .bind(item.phase)
    .bind(item.content)
    .bind(item.status)
    .bind(item.tool_call_id)
    .bind(item.stream_kind)
    .bind(metadata_json)
    .execute(pool)
    .await
    .ok()?;
    Some(result.last_insert_rowid())
}

async fn finish_tool_call(
    pool: &SqlitePool,
    session_id: &str,
    tool_call_id: &str,
    tool_name: &str,
    ok: bool,
    result: &str,
    result_event_id: i64,
) {
    let status = if ok { "success" } else { "error" };
    let now: DateTime<Utc> = Utc::now();
    let row = sqlx::query(
        r#"
        SELECT id, item_id FROM tool_calls
        WHERE session_id = ?
          AND status = 'running'
          AND ((tool_call_id = ? AND ? != '') OR (tool_name = ? AND ? = ''))
        ORDER BY id DESC LIMIT 1
        "#,
    )
    .bind(session_id)
    .bind(tool_call_id)
    .bind(tool_call_id)
    .bind(tool_name)
    .bind(tool_call_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    let Some(row) = row else { return };
    let call_id: i64 = row.get("id");
    let item_id: i64 = row.get("item_id");
    let _ = sqlx::query(
        "UPDATE tool_calls SET result_text = ?, status = ?, finished_at = ?, result_event_id = ? WHERE id = ?",
    )
    .bind(result)
    .bind(status)
    .bind(now.to_rfc3339())
    .bind(result_event_id)
    .bind(call_id)
    .execute(pool)
    .await;
    let _ = sqlx::query("UPDATE chat_items SET content = ?, status = ? WHERE id = ?")
        .bind(tool_name)
        .bind(status)
        .bind(item_id)
        .execute(pool)
        .await;
}

struct NewEvent<'a> {
    session_id: &'a str,
    run_id: &'a str,
    phase: &'a str,
    generation_id: i64,
    reboot_depth: i64,
    event_type: &'a str,
    turn: Option<i64>,
    payload: &'a Value,
}

async fn insert_event(
    pool: &SqlitePool,
    event_seqs: &mut HashMap<String, i64>,
    event: NewEvent<'_>,
) -> Option<i64> {
    let event_seq = next_event_seq(pool, event_seqs, event.session_id).await;
    let now: DateTime<Utc> = Utc::now();
    let payload_json = serde_json::to_string(event.payload).unwrap_or_else(|_| "{}".into());
    let result = sqlx::query(
        "INSERT INTO events (session_id, run_id, event_seq, ts, phase, generation_id, reboot_depth, event_type, turn, payload_json) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(event.session_id)
    .bind(event.run_id)
    .bind(event_seq)
    .bind(now.to_rfc3339())
    .bind(event.phase)
    .bind(event.generation_id)
    .bind(event.reboot_depth)
    .bind(event.event_type)
    .bind(event.turn)
    .bind(payload_json)
    .execute(pool)
    .await
    .ok()?;
    Some(result.last_insert_rowid())
}

async fn next_event_seq(
    pool: &SqlitePool,
    seqs: &mut HashMap<String, i64>,
    session_id: &str,
) -> i64 {
    if let Some(seq) = seqs.get_mut(session_id) {
        *seq += 1;
        return *seq;
    }
    let seq = sqlx::query(
        "SELECT COALESCE(MAX(event_seq), 0) + 1 AS next_seq FROM events WHERE session_id = ?",
    )
    .bind(session_id)
    .fetch_one(pool)
    .await
    .ok()
    .and_then(|row| row.try_get::<i64, _>("next_seq").ok())
    .unwrap_or(1);
    seqs.insert(session_id.to_string(), seq);
    seq
}

async fn next_item_seq(
    pool: &SqlitePool,
    seqs: &mut HashMap<String, i64>,
    session_id: &str,
) -> i64 {
    if let Some(seq) = seqs.get_mut(session_id) {
        *seq += 1;
        return *seq;
    }
    let seq = sqlx::query(
        "SELECT COALESCE(MAX(item_seq), 0) + 1 AS next_seq FROM chat_items WHERE session_id = ?",
    )
    .bind(session_id)
    .fetch_one(pool)
    .await
    .ok()
    .and_then(|row| row.try_get::<i64, _>("next_seq").ok())
    .unwrap_or(1);
    seqs.insert(session_id.to_string(), seq);
    seq
}

async fn next_chunk_seq(pool: &SqlitePool, item_id: i64) -> i64 {
    sqlx::query(
        "SELECT COALESCE(MAX(chunk_seq), 0) + 1 AS next_seq FROM stream_chunks WHERE item_id = ?",
    )
    .bind(item_id)
    .fetch_one(pool)
    .await
    .ok()
    .and_then(|row| row.try_get::<i64, _>("next_seq").ok())
    .unwrap_or(1)
}

fn chat_item_from_row(row: sqlx::sqlite::SqliteRow) -> ChatItemRecord {
    let metadata_json: String = row.get("metadata_json");
    ChatItemRecord {
        id: row.get("id"),
        session_id: row.get("session_id"),
        run_id: row.get("run_id"),
        item_seq: row.get("item_seq"),
        source_event_id: row.try_get("source_event_id").ok(),
        ts: row.get("ts"),
        kind: row.get("kind"),
        role: row.try_get("role").ok(),
        turn: row.try_get("turn").ok(),
        generation_id: row.get("generation_id"),
        reboot_depth: row.get("reboot_depth"),
        phase: row.get("phase"),
        content: row.get("content"),
        status: row.get("status"),
        tool_call_id: row.try_get("tool_call_id").ok(),
        tool_call_db_id: row.try_get("tool_call_db_id").ok(),
        stream_kind: row.try_get("stream_kind").ok(),
        metadata: serde_json::from_str(&metadata_json).unwrap_or_else(|_| serde_json::json!({})),
    }
}

fn session_summary_from_row(row: sqlx::sqlite::SqliteRow) -> SessionSummary {
    let metadata_json: Option<String> = row.try_get("metadata_json").ok();
    SessionSummary {
        id: row.get("id"),
        name: row.try_get("name").unwrap_or_default(),
        workspace_path: row.try_get("workspace_path").unwrap_or_default(),
        workspace_kind: row
            .try_get("workspace_kind")
            .unwrap_or_else(|_| "managed".to_string()),
        session_dir: row.try_get("session_dir").unwrap_or_default(),
        created_at: row.try_get("created_at").unwrap_or_default(),
        updated_at: row.try_get("updated_at").unwrap_or_default(),
        started_at: row.try_get("started_at").unwrap_or_default(),
        ended_at: row.try_get("ended_at").ok(),
        status: row.get("status"),
        initial_user_text: row.try_get("initial_user_text").unwrap_or_default(),
        last_message_preview: row.try_get("last_message_preview").unwrap_or_default(),
        metadata: metadata_json
            .as_deref()
            .and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or_else(|| serde_json::json!({})),
    }
}

fn tool_call_from_row(row: sqlx::sqlite::SqliteRow) -> ToolCallRecord {
    let args_json: String = row.get("args_json");
    ToolCallRecord {
        id: row.get("id"),
        session_id: row.get("session_id"),
        run_id: row.get("run_id"),
        item_id: row.get("item_id"),
        tool_call_id: row.get("tool_call_id"),
        start_event_id: row.get("start_event_id"),
        result_event_id: row.try_get("result_event_id").ok(),
        turn: row.try_get("turn").ok(),
        tool_name: row.get("tool_name"),
        args: serde_json::from_str(&args_json).unwrap_or_else(|_| serde_json::json!({})),
        result_text: row.try_get("result_text").ok(),
        status: row.get("status"),
        started_at: row.get("started_at"),
        finished_at: row.try_get("finished_at").ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn writes_session_and_ordered_events() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("runs.sqlite");
        let log = RunLog::init(&db).await.unwrap();
        let sid = "test-session".to_string();
        log.start_session(&sid, "hello", "main", 0);
        log.event(EventRecord {
            session_id: sid.clone(),
            run_id: "run-1".into(),
            event_type: "turn_start".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"turn": 1}),
        });
        log.event(EventRecord {
            session_id: sid.clone(),
            run_id: "run-1".into(),
            event_type: "turn_end".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"turn": 1}),
        });
        log.end_session(&sid, "completed");
        log.flush().await;

        let count: i64 = sqlx::query("SELECT COUNT(*) AS c FROM events WHERE session_id = ?")
            .bind(&sid)
            .fetch_one(&log.pool)
            .await
            .unwrap()
            .try_get("c")
            .unwrap();
        assert_eq!(count, 2);
    }

    #[tokio::test]
    async fn writes_read_model_for_messages_streams_and_tools() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("runs.sqlite");
        let log = RunLog::init(&db).await.unwrap();
        let sid = "ui-session".to_string();
        log.start_session(&sid, "hello", "main", 0);
        log.event(EventRecord {
            session_id: sid.clone(),
            run_id: "run-1".into(),
            event_type: "user_message".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"text": "hello"}),
        });
        log.stream_chunk(StreamChunkEvent {
            session_id: sid.clone(),
            run_id: "run-1".into(),
            kind: "reasoning".into(),
            content: "think ".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
        });
        log.stream_chunk(StreamChunkEvent {
            session_id: sid.clone(),
            run_id: "run-1".into(),
            kind: "reasoning".into(),
            content: "more".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
        });
        log.event(EventRecord {
            session_id: sid.clone(),
            run_id: "run-1".into(),
            event_type: "tool_start".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"tool_call_id": "call_1", "tool_name": "read_file", "arguments": {"path": "README.md"}}),
        });
        log.event(EventRecord {
            session_id: sid.clone(),
            run_id: "run-1".into(),
            event_type: "tool_result".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"tool_call_id": "call_1", "tool_name": "read_file", "ok": true, "result": "done"}),
        });
        log.event(EventRecord {
            session_id: sid.clone(),
            run_id: "run-1".into(),
            event_type: "model_response".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"assistant_text": "answer", "reasoning": "think more"}),
        });
        log.flush().await;

        let timeline = log.load_chat_timeline(&sid, None, 20).await.unwrap();
        let summary: Vec<(&str, &str, i64)> = timeline
            .iter()
            .map(|item| (item.kind.as_str(), item.content.as_str(), item.item_seq))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("message", "hello", 1),
                ("reasoning", "think more", 2),
                ("tool", "read_file", 3),
                ("assistant", "answer", 4),
            ]
        );
        assert!(
            timeline
                .iter()
                .any(|item| item.role.as_deref() == Some("user"))
        );
        assert!(
            timeline
                .iter()
                .any(|item| item.role.as_deref() == Some("user") && item.turn == Some(1))
        );
        assert!(timeline.iter().any(|item| item.kind == "reasoning"
            && item.content == "think more"
            && item.turn == Some(1)));
        assert!(
            timeline
                .iter()
                .any(|item| item.kind == "assistant" && item.content == "answer")
        );
        let tool_item = timeline.iter().find(|item| item.kind == "tool").unwrap();
        assert_eq!(tool_item.status, "success");

        let chunks = log
            .load_stream_chunks(
                timeline
                    .iter()
                    .find(|item| item.kind == "reasoning")
                    .unwrap()
                    .id,
                None,
            )
            .await
            .unwrap();
        assert_eq!(chunks.len(), 2);
        assert!(chunks.iter().all(|chunk| chunk.run_id == "run-1"));
        assert_eq!(chunks[0].chunk_seq, 1);
        assert_eq!(chunks[1].chunk_seq, 2);
    }

    #[tokio::test]
    async fn separates_stream_items_by_run_and_turn() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("runs.sqlite");
        let log = RunLog::init(&db).await.unwrap();
        let sid = "split-session".to_string();
        log.start_session(&sid, "hello", "main", 0);
        for (run_id, turn, content) in [
            ("run-1", Some(1), "first"),
            ("run-2", Some(1), "second"),
            ("run-2", Some(2), "third"),
        ] {
            log.stream_chunk(StreamChunkEvent {
                session_id: sid.clone(),
                run_id: run_id.into(),
                kind: "reasoning".into(),
                content: content.into(),
                turn,
                generation_id: 0,
                reboot_depth: 0,
                phase: "main".into(),
            });
        }
        log.flush().await;

        let timeline = log.load_chat_timeline(&sid, None, 20).await.unwrap();
        let reasoning: Vec<(&str, Option<i64>, &str)> = timeline
            .iter()
            .filter(|item| item.kind == "reasoning")
            .map(|item| (item.run_id.as_str(), item.turn, item.content.as_str()))
            .collect();
        assert_eq!(
            reasoning,
            vec![
                ("run-1", Some(1), "first"),
                ("run-2", Some(1), "second"),
                ("run-2", Some(2), "third"),
            ]
        );
    }
}
