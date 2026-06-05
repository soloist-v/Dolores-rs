use crate::database::{
    crud::common::ensure_column,
    model::{HistoryMessageRecord, StateSnapshotRecord},
};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rig_core::message::Message;
use serde_json::Value;
use sqlx::{Row, SqlitePool};

pub(crate) async fn create_schema(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS history_messages (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL,
            conversation_seq INTEGER NOT NULL,
            ts TEXT NOT NULL,
            role TEXT NOT NULL,
            message_json TEXT NOT NULL
        );
        "#,
    )
    .execute(pool)
    .await?;
    ensure_column(
        pool,
        "history_messages",
        "metadata_json",
        "TEXT NOT NULL DEFAULT '{}'",
    )
    .await?;
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS state_snapshots (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL,
            history_message_id INTEGER,
            ts TEXT NOT NULL,
            state_json TEXT NOT NULL,
            FOREIGN KEY(history_message_id) REFERENCES history_messages(id) ON DELETE SET NULL
        );
        "#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_history_messages_session_id ON history_messages(session_id, id);",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_history_messages_session_seq ON history_messages(session_id, conversation_seq);",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_state_snapshots_session_id ON state_snapshots(session_id, id);",
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub(crate) async fn insert_history_message(
    pool: &SqlitePool,
    session_id: &str,
    conversation_seq: u64,
    ts: DateTime<Utc>,
    message: &Message,
    metadata: &Value,
) -> Result<i64> {
    let message_json = serde_json::to_string(message)?;
    let metadata_json = if metadata.is_null() {
        "{}".to_string()
    } else {
        serde_json::to_string(metadata)?
    };
    let history_message_id = sqlx::query(
        r#"
        INSERT INTO history_messages (session_id, conversation_seq, ts, role, message_json, metadata_json)
        VALUES (?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(session_id)
    .bind(conversation_seq as i64)
    .bind(ts.to_rfc3339())
    .bind(message_role(message))
    .bind(message_json)
    .bind(metadata_json)
    .execute(pool)
    .await?
    .last_insert_rowid();
    Ok(history_message_id)
}

pub(crate) async fn latest_history_message_id(
    pool: &SqlitePool,
    session_id: &str,
) -> Result<Option<i64>> {
    let row = sqlx::query(
        "SELECT id FROM history_messages WHERE session_id = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(session_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| row.get("id")))
}

pub(crate) async fn insert_state_snapshot(
    pool: &SqlitePool,
    session_id: &str,
    history_message_id: Option<i64>,
    ts: DateTime<Utc>,
    state: &Value,
) -> Result<()> {
    sqlx::query(
        r#"
        INSERT INTO state_snapshots (session_id, history_message_id, ts, state_json)
        VALUES (?, ?, ?, ?)
        "#,
    )
    .bind(session_id)
    .bind(history_message_id)
    .bind(ts.to_rfc3339())
    .bind(serde_json::to_string(state)?)
    .execute(pool)
    .await?;
    Ok(())
}

pub(crate) async fn latest_state_snapshot(
    pool: &SqlitePool,
    session_id: &str,
) -> Result<Option<StateSnapshotRecord>> {
    let Some(row) = sqlx::query(
        r#"
        SELECT id, session_id, history_message_id, ts, state_json
        FROM state_snapshots
        WHERE session_id = ?
        ORDER BY id DESC
        LIMIT 1
        "#,
    )
    .bind(session_id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    Ok(Some(state_snapshot_from_row(row)?))
}

pub(crate) async fn history_messages_until(
    pool: &SqlitePool,
    session_id: &str,
    history_message_id: Option<i64>,
) -> Result<Vec<HistoryMessageRecord>> {
    let rows = if let Some(history_message_id) = history_message_id {
        sqlx::query(
            r#"
            SELECT id, session_id, conversation_seq, ts, role, message_json
            FROM history_messages
            WHERE session_id = ? AND id <= ?
            ORDER BY id ASC
            "#,
        )
        .bind(session_id)
        .bind(history_message_id)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query(
            r#"
            SELECT id, session_id, conversation_seq, ts, role, message_json
            FROM history_messages
            WHERE session_id = ?
            ORDER BY id ASC
            "#,
        )
        .bind(session_id)
        .fetch_all(pool)
        .await?
    };
    rows.into_iter().map(history_message_from_row).collect()
}

pub(crate) async fn reset_from_user_message_index(
    pool: &SqlitePool,
    session_id: &str,
    user_message_index: i64,
) -> Result<Option<Message>> {
    if user_message_index <= 0 {
        return Ok(None);
    }
    let Some(row) = sqlx::query(
        r#"
        SELECT id, message_json
        FROM history_messages
        WHERE session_id = ?
          AND role = 'user'
          AND COALESCE(json_extract(metadata_json, '$.synthetic'), 0) != 1
        ORDER BY id ASC
        LIMIT 1 OFFSET ?
        "#,
    )
    .bind(session_id)
    .bind(user_message_index - 1)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    let history_message_id: i64 = row.get("id");
    let message_json: String = row.get("message_json");
    let message: Message =
        serde_json::from_str(&message_json).context("failed to parse reset user message")?;

    sqlx::query(
        r#"
        DELETE FROM state_snapshots
        WHERE session_id = ?
          AND history_message_id IS NOT NULL
          AND history_message_id >= ?
        "#,
    )
    .bind(session_id)
    .bind(history_message_id)
    .execute(pool)
    .await?;

    sqlx::query("DELETE FROM history_messages WHERE session_id = ? AND id >= ?")
        .bind(session_id)
        .bind(history_message_id)
        .execute(pool)
        .await?;

    Ok(Some(message))
}

fn message_role(message: &Message) -> &'static str {
    match message {
        Message::System { .. } => "system",
        Message::User { .. } => "user",
        Message::Assistant { .. } => "assistant",
    }
}

fn history_message_from_row(row: sqlx::sqlite::SqliteRow) -> Result<HistoryMessageRecord> {
    let message_json: String = row.get("message_json");
    let conversation_seq = row
        .try_get::<i64, _>("conversation_seq")
        .unwrap_or(0)
        .max(0) as u64;
    Ok(HistoryMessageRecord {
        id: row.get("id"),
        session_id: row.get("session_id"),
        conversation_seq,
        ts: row.get("ts"),
        role: row.get("role"),
        message: serde_json::from_str(&message_json).context("failed to parse history message")?,
    })
}

fn state_snapshot_from_row(row: sqlx::sqlite::SqliteRow) -> Result<StateSnapshotRecord> {
    let state_json: String = row.get("state_json");
    Ok(StateSnapshotRecord {
        id: row.get("id"),
        session_id: row.get("session_id"),
        history_message_id: row.try_get("history_message_id").ok(),
        ts: row.get("ts"),
        state: serde_json::from_str(&state_json).context("failed to parse state snapshot")?,
    })
}
