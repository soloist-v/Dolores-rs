use anyhow::Result;
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use std::collections::HashMap;
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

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
    Flush(oneshot::Sender<()>),
}

#[derive(Clone)]
pub struct RunLog {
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
        tokio::spawn(writer_loop(pool, receiver));
        Ok(Self { sender })
    }

    pub fn start_session(
        &self,
        initial_user_text: impl Into<String>,
        private_dir_id: impl Into<String>,
        root_generation_id: i64,
    ) -> String {
        let session_id = Uuid::new_v4().simple().to_string();
        let _ = self.sender.send(Op::StartSession {
            session_id: session_id.clone(),
            initial_user_text: initial_user_text.into(),
            private_dir_id: private_dir_id.into(),
            root_generation_id,
        });
        session_id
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

    pub async fn flush(&self) {
        let (tx, rx) = oneshot::channel();
        let _ = self.sender.send(Op::Flush(tx));
        let _ = rx.await;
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
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_events_session_seq ON events(session_id, seq);")
        .execute(pool)
        .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_events_event_type ON events(event_type);")
        .execute(pool)
        .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_sessions_status ON sessions(status);")
        .execute(pool)
        .await?;
    Ok(())
}

async fn writer_loop(pool: SqlitePool, mut receiver: mpsc::UnboundedReceiver<Op>) {
    let mut seqs: HashMap<String, i64> = HashMap::new();
    while let Some(op) = receiver.recv().await {
        match op {
            Op::StartSession {
                session_id,
                initial_user_text,
                private_dir_id,
                root_generation_id,
            } => {
                seqs.entry(session_id.clone()).or_insert(0);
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
                .bind(session_id)
                .bind(seq)
                .bind(now.to_rfc3339())
                .bind(phase)
                .bind(generation_id)
                .bind(reboot_depth)
                .bind(event_type)
                .bind(turn)
                .bind(payload_json)
                .execute(&pool)
                .await;
            }
            Op::Flush(done) => {
                let _ = done.send(());
            }
        }
    }
}

async fn next_seq(pool: &SqlitePool, seqs: &mut HashMap<String, i64>, session_id: &str) -> i64 {
    if let Some(seq) = seqs.get_mut(session_id) {
        *seq += 1;
        return *seq;
    }
    let max_seq =
        sqlx::query("SELECT COALESCE(MAX(seq), 0) AS max_seq FROM events WHERE session_id = ?")
            .bind(session_id)
            .fetch_one(pool)
            .await
            .ok()
            .and_then(|row| row.try_get::<i64, _>("max_seq").ok())
            .unwrap_or(0);
    let seq = max_seq + 1;
    seqs.insert(session_id.to_string(), seq);
    seq
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn writes_session_and_ordered_events() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("runs.sqlite");
        let log = RunLog::init(&db).await.unwrap();
        let sid = log.start_session("hello", "main", 0);
        log.event(EventRecord {
            session_id: sid.clone(),
            event_type: "turn_start".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: serde_json::json!({"turn": 1}),
        });
        log.event(EventRecord {
            session_id: sid.clone(),
            event_type: "turn_end".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: serde_json::json!({"turn": 1}),
        });
        log.end_session(&sid, "completed");
        log.flush().await;

        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(SqliteConnectOptions::new().filename(&db))
            .await
            .unwrap();
        let count: i64 = sqlx::query("SELECT COUNT(*) AS c FROM events WHERE session_id = ?")
            .bind(&sid)
            .fetch_one(&pool)
            .await
            .unwrap()
            .try_get("c")
            .unwrap();
        let max_seq: i64 = sqlx::query("SELECT MAX(seq) AS m FROM events WHERE session_id = ?")
            .bind(&sid)
            .fetch_one(&pool)
            .await
            .unwrap()
            .try_get("m")
            .unwrap();
        assert_eq!(count, 2);
        assert_eq!(max_seq, 2);
    }
}
