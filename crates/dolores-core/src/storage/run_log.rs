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
        phase: String,
        generation_id: i64,
        reboot_depth: i64,
        event_type: String,
        turn: Option<i64>,
        payload: Value,
    },
    StreamChunk {
        session_id: String,
        kind: String,
        content: String,
    },
    Flush(oneshot::Sender<()>),
}

#[derive(Clone)]
pub struct RunLog {
    pool: SqlitePool,
    sender: mpsc::UnboundedSender<Op>,
}

#[derive(Debug, Clone)]
pub struct EventRecord {
    pub session_id: String,
    pub event_type: String,
    pub turn: Option<i64>,
    pub generation_id: i64,
    pub reboot_depth: i64,
    pub phase: String,
    pub payload: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub status: String,
    pub initial_user_text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatItemRecord {
    pub id: i64,
    pub session_id: String,
    pub seq: i64,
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
    pub stream_kind: Option<String>,
    pub metadata: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCallRecord {
    pub id: i64,
    pub session_id: String,
    pub item_id: i64,
    pub tool_call_id: String,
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
            .max_connections(1)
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
            phase: record.phase,
            generation_id: record.generation_id,
            reboot_depth: record.reboot_depth,
            event_type: record.event_type,
            turn: record.turn,
            payload: record.payload,
        });
    }

    pub fn stream_chunk(&self, session_id: impl Into<String>, kind: &str, content: &str) {
        if content.is_empty() {
            return;
        }
        let _ = self.sender.send(Op::StreamChunk {
            session_id: session_id.into(),
            kind: kind.to_string(),
            content: content.to_string(),
        });
    }

    pub async fn flush(&self) {
        let (tx, rx) = oneshot::channel();
        let _ = self.sender.send(Op::Flush(tx));
        let _ = rx.await;
    }

    pub async fn list_sessions(&self) -> Result<Vec<SessionSummary>> {
        let rows = sqlx::query(
            "SELECT id, started_at, ended_at, status, initial_user_text FROM sessions ORDER BY started_at DESC",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| SessionSummary {
                id: row.get("id"),
                started_at: row.get("started_at"),
                ended_at: row.try_get("ended_at").ok(),
                status: row.get("status"),
                initial_user_text: row.get("initial_user_text"),
            })
            .collect())
    }

    pub async fn get_session(&self, session_id: &str) -> Result<Option<SessionSummary>> {
        let row = sqlx::query(
            "SELECT id, started_at, ended_at, status, initial_user_text FROM sessions WHERE id = ?",
        )
        .bind(session_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|row| SessionSummary {
            id: row.get("id"),
            started_at: row.get("started_at"),
            ended_at: row.try_get("ended_at").ok(),
            status: row.get("status"),
            initial_user_text: row.get("initial_user_text"),
        }))
    }

    pub async fn load_chat_timeline(
        &self,
        session_id: &str,
        after_seq: Option<i64>,
        limit: i64,
    ) -> Result<Vec<ChatItemRecord>> {
        let rows = sqlx::query(
            r#"
            SELECT id, session_id, seq, ts, kind, role, turn, generation_id, reboot_depth, phase,
                   content, status, tool_call_id, stream_kind, metadata_json
            FROM chat_items
            WHERE session_id = ? AND seq > ?
            ORDER BY seq ASC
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
            SELECT id, session_id, item_id, tool_call_id, turn, tool_name, args_json,
                   result_text, status, started_at, finished_at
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
            SELECT id, item_id, session_id, chunk_seq, ts, kind, content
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
            started_at TEXT NOT NULL,
            ended_at TEXT,
            status TEXT NOT NULL,
            initial_user_text TEXT NOT NULL,
            private_dir_id TEXT NOT NULL,
            root_generation_id INTEGER NOT NULL,
            metadata_json TEXT
        );
        "#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS events (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL,
            seq INTEGER NOT NULL,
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
            seq INTEGER NOT NULL,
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
            FOREIGN KEY(session_id) REFERENCES sessions(id) ON DELETE CASCADE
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
            chunk_seq INTEGER NOT NULL,
            ts TEXT NOT NULL,
            kind TEXT NOT NULL,
            content TEXT NOT NULL,
            FOREIGN KEY(item_id) REFERENCES chat_items(id) ON DELETE CASCADE,
            FOREIGN KEY(session_id) REFERENCES sessions(id) ON DELETE CASCADE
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
            item_id INTEGER NOT NULL,
            tool_call_id TEXT NOT NULL,
            seq INTEGER NOT NULL,
            turn INTEGER,
            tool_name TEXT NOT NULL,
            args_json TEXT NOT NULL,
            result_text TEXT,
            status TEXT NOT NULL,
            started_at TEXT NOT NULL,
            finished_at TEXT,
            FOREIGN KEY(item_id) REFERENCES chat_items(id) ON DELETE CASCADE,
            FOREIGN KEY(session_id) REFERENCES sessions(id) ON DELETE CASCADE
        );
        "#,
    )
    .execute(pool)
    .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_events_session_seq ON events(session_id, seq);")
        .execute(pool)
        .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_events_event_type ON events(event_type);")
        .execute(pool)
        .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_sessions_status ON sessions(status);")
        .execute(pool)
        .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_chat_items_session_seq ON chat_items(session_id, seq);",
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

async fn writer_loop(pool: SqlitePool, mut receiver: mpsc::UnboundedReceiver<Op>) {
    let mut seqs: HashMap<String, i64> = HashMap::new();
    let mut stream_items: HashMap<(String, String), i64> = HashMap::new();
    while let Some(op) = receiver.recv().await {
        match op {
            Op::StartSession {
                session_id,
                initial_user_text,
                private_dir_id,
                root_generation_id,
            } => {
                seqs.entry(session_id.clone()).or_insert(0);
                stream_items.retain(|(sid, _), _| sid != &session_id);
                let now: DateTime<Utc> = Utc::now();
                let _ = sqlx::query(
                    "INSERT OR REPLACE INTO sessions (id, started_at, status, initial_user_text, private_dir_id, root_generation_id, metadata_json) VALUES (?, ?, 'running', ?, ?, ?, NULL)",
                )
                .bind(session_id)
                .bind(now.to_rfc3339())
                .bind(initial_user_text)
                .bind(private_dir_id)
                .bind(root_generation_id)
                .execute(&pool)
                .await;
            }
            Op::EndSession { session_id, status } => {
                stream_items.retain(|(sid, _), _| sid != &session_id);
                let now: DateTime<Utc> = Utc::now();
                let _ = sqlx::query("UPDATE sessions SET ended_at = ?, status = ? WHERE id = ?")
                    .bind(now.to_rfc3339())
                    .bind(status)
                    .bind(session_id)
                    .execute(&pool)
                    .await;
            }
            Op::Event {
                session_id,
                phase,
                generation_id,
                reboot_depth,
                event_type,
                turn,
                payload,
            } => {
                let seq = next_seq(&pool, &mut seqs, &session_id).await;
                let now: DateTime<Utc> = Utc::now();
                let payload_json = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into());
                let _ = sqlx::query(
                    "INSERT INTO events (session_id, seq, ts, phase, generation_id, reboot_depth, event_type, turn, payload_json) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(&session_id)
                .bind(seq)
                .bind(now.to_rfc3339())
                .bind(&phase)
                .bind(generation_id)
                .bind(reboot_depth)
                .bind(&event_type)
                .bind(turn)
                .bind(payload_json)
                .execute(&pool)
                .await;
                mirror_event_to_read_model(
                    &pool,
                    &mut seqs,
                    &mut stream_items,
                    MirrorEvent {
                        session_id,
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
            Op::StreamChunk {
                session_id,
                kind,
                content,
            } => {
                let _ = append_stream_chunk(
                    &pool,
                    &mut seqs,
                    &mut stream_items,
                    &session_id,
                    &kind,
                    &content,
                )
                .await;
            }
            Op::Flush(done) => {
                let _ = done.send(());
            }
        }
    }
}

struct MirrorEvent {
    session_id: String,
    phase: String,
    generation_id: i64,
    reboot_depth: i64,
    event_type: String,
    turn: Option<i64>,
    payload: Value,
}

async fn mirror_event_to_read_model(
    pool: &SqlitePool,
    seqs: &mut HashMap<String, i64>,
    stream_items: &mut HashMap<(String, String), i64>,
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
            let _ = insert_chat_item(
                pool,
                seqs,
                NewChatItem {
                    session_id: &event.session_id,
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
                complete_stream_or_insert(pool, seqs, stream_items, &event, "thinking", reasoning)
                    .await;
            }
            if !assistant.trim().is_empty() {
                complete_stream_or_insert(pool, seqs, stream_items, &event, "assistant", assistant)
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
                seqs,
                NewChatItem {
                    session_id: &event.session_id,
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
                let seq = next_seq(pool, seqs, &event.session_id).await;
                let _ = sqlx::query(
                    "INSERT INTO tool_calls (session_id, item_id, tool_call_id, seq, turn, tool_name, args_json, status, started_at) VALUES (?, ?, ?, ?, ?, ?, ?, 'running', ?)",
                )
                .bind(&event.session_id)
                .bind(item_id)
                .bind(tool_call_id)
                .bind(seq)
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
            )
            .await;
        }
        _ => {}
    }
}

async fn complete_stream_or_insert(
    pool: &SqlitePool,
    seqs: &mut HashMap<String, i64>,
    stream_items: &mut HashMap<(String, String), i64>,
    event: &MirrorEvent,
    stream_kind: &str,
    content: &str,
) {
    let key = (event.session_id.clone(), stream_kind.to_string());
    if let Some(item_id) = stream_items.remove(&key) {
        let _ = sqlx::query("UPDATE chat_items SET content = ?, status = 'complete' WHERE id = ?")
            .bind(content)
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
        seqs,
        NewChatItem {
            session_id: &event.session_id,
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
    seqs: &mut HashMap<String, i64>,
    stream_items: &mut HashMap<(String, String), i64>,
    session_id: &str,
    kind: &str,
    content: &str,
) -> Result<()> {
    let key = (session_id.to_string(), kind.to_string());
    let item_id = if let Some(item_id) = stream_items.get(&key).copied() {
        item_id
    } else {
        let role = if kind == "assistant" {
            Some("assistant")
        } else {
            None
        };
        let item_id = insert_chat_item(
            pool,
            seqs,
            NewChatItem {
                session_id,
                kind,
                role,
                turn: None,
                generation_id: 0,
                reboot_depth: 0,
                phase: "main",
                content: "",
                status: "streaming",
                tool_call_id: None,
                stream_kind: Some(kind),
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
        "INSERT INTO stream_chunks (item_id, session_id, chunk_seq, ts, kind, content) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(item_id)
    .bind(session_id)
    .bind(chunk_seq)
    .bind(now.to_rfc3339())
    .bind(kind)
    .bind(content)
    .execute(pool)
    .await?;
    sqlx::query("UPDATE chat_items SET content = content || ? WHERE id = ?")
        .bind(content)
        .bind(item_id)
        .execute(pool)
        .await?;
    Ok(())
}

struct NewChatItem<'a> {
    session_id: &'a str,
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
    seqs: &mut HashMap<String, i64>,
    item: NewChatItem<'_>,
) -> Option<i64> {
    let seq = next_seq(pool, seqs, item.session_id).await;
    let now: DateTime<Utc> = Utc::now();
    let metadata_json = if item.metadata.is_null() {
        "{}".to_string()
    } else {
        serde_json::to_string(item.metadata).unwrap_or_else(|_| "{}".into())
    };
    let result = sqlx::query(
        r#"
        INSERT INTO chat_items
        (session_id, seq, ts, kind, role, turn, generation_id, reboot_depth, phase,
         content, status, tool_call_id, stream_kind, metadata_json)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(item.session_id)
    .bind(seq)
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
        "UPDATE tool_calls SET result_text = ?, status = ?, finished_at = ? WHERE id = ?",
    )
    .bind(result)
    .bind(status)
    .bind(now.to_rfc3339())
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

async fn next_seq(pool: &SqlitePool, seqs: &mut HashMap<String, i64>, session_id: &str) -> i64 {
    if let Some(seq) = seqs.get_mut(session_id) {
        *seq += 1;
        return *seq;
    }
    let max_events =
        sqlx::query("SELECT COALESCE(MAX(seq), 0) AS max_seq FROM events WHERE session_id = ?")
            .bind(session_id)
            .fetch_one(pool)
            .await
            .ok()
            .and_then(|row| row.try_get::<i64, _>("max_seq").ok())
            .unwrap_or(0);
    let max_items =
        sqlx::query("SELECT COALESCE(MAX(seq), 0) AS max_seq FROM chat_items WHERE session_id = ?")
            .bind(session_id)
            .fetch_one(pool)
            .await
            .ok()
            .and_then(|row| row.try_get::<i64, _>("max_seq").ok())
            .unwrap_or(0);
    let seq = max_events.max(max_items) + 1;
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
        seq: row.get("seq"),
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
        stream_kind: row.try_get("stream_kind").ok(),
        metadata: serde_json::from_str(&metadata_json).unwrap_or_else(|_| serde_json::json!({})),
    }
}

fn tool_call_from_row(row: sqlx::sqlite::SqliteRow) -> ToolCallRecord {
    let args_json: String = row.get("args_json");
    ToolCallRecord {
        id: row.get("id"),
        session_id: row.get("session_id"),
        item_id: row.get("item_id"),
        tool_call_id: row.get("tool_call_id"),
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
            event_type: "turn_start".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"turn": 1}),
        });
        log.event(EventRecord {
            session_id: sid.clone(),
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
            event_type: "user_message".into(),
            turn: None,
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"text": "hello"}),
        });
        log.stream_chunk(&sid, "thinking", "think ");
        log.stream_chunk(&sid, "thinking", "more");
        log.event(EventRecord {
            session_id: sid.clone(),
            event_type: "tool_start".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"tool_call_id": "call_1", "tool_name": "read_file", "arguments": {"path": "README.md"}}),
        });
        log.event(EventRecord {
            session_id: sid.clone(),
            event_type: "tool_result".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"tool_call_id": "call_1", "tool_name": "read_file", "ok": true, "result": "done"}),
        });
        log.event(EventRecord {
            session_id: sid.clone(),
            event_type: "model_response".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"assistant_text": "answer", "reasoning": "think more"}),
        });
        log.flush().await;

        let timeline = log.load_chat_timeline(&sid, None, 20).await.unwrap();
        assert!(
            timeline
                .iter()
                .any(|item| item.role.as_deref() == Some("user"))
        );
        assert!(
            timeline
                .iter()
                .any(|item| item.kind == "thinking" && item.content == "think more")
        );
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
                    .find(|item| item.kind == "thinking")
                    .unwrap()
                    .id,
                None,
            )
            .await
            .unwrap();
        assert_eq!(chunks.len(), 2);
    }
}
