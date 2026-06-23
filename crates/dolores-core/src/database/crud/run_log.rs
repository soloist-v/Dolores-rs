use crate::database::crud::common::ensure_column;
use crate::database::model::{
    ChatItemRecord, ChatTimelinePage, SessionMetadata, SessionStatus, SessionSummary,
    StreamChunkRecord, ToolCallRecord, WorkspaceKind,
};
use crate::input::user_content_text_from_value;
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{Row, SqlitePool};
use std::collections::HashMap;

pub(crate) async fn create_schema(pool: &SqlitePool) -> Result<()> {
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
            metadata_json TEXT NOT NULL DEFAULT '{}',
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
    ensure_column(
        pool,
        "tool_calls",
        "metadata_json",
        "TEXT NOT NULL DEFAULT '{}'",
    )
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

pub(crate) async fn ping(pool: &SqlitePool) -> Result<()> {
    sqlx::query("SELECT 1").execute(pool).await?;
    Ok(())
}

pub(crate) async fn upsert_session_metadata(
    pool: &SqlitePool,
    metadata: SessionMetadata,
) -> Result<()> {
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
    .bind(metadata.workspace_kind.as_str())
    .bind(metadata.session_dir)
    .bind(now.to_rfc3339())
    .bind(now.to_rfc3339())
    .bind(now.to_rfc3339())
    .bind(metadata.status.as_str())
    .bind(serde_json::to_string(&metadata.metadata)?)
    .execute(pool)
    .await?;
    Ok(())
}

pub(crate) async fn start_session(
    pool: &SqlitePool,
    session_id: &str,
    initial_user_text: &str,
    private_dir_id: &str,
    root_generation_id: i64,
) {
    let now: DateTime<Utc> = Utc::now();
    let _ = sqlx::query(
        r#"
        INSERT INTO sessions
            (id, created_at, updated_at, started_at, status, initial_user_text,
             private_dir_id, root_generation_id, last_message_preview, metadata_json)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, '{}')
        ON CONFLICT(id) DO UPDATE SET
            updated_at = excluded.updated_at,
            started_at = excluded.started_at,
            ended_at = NULL,
            status = excluded.status,
            initial_user_text = CASE
                WHEN TRIM(sessions.initial_user_text) = '' THEN excluded.initial_user_text
                ELSE sessions.initial_user_text
            END,
            private_dir_id = excluded.private_dir_id,
            root_generation_id = excluded.root_generation_id,
            last_message_preview = excluded.last_message_preview
        "#,
    )
    .bind(session_id)
    .bind(now.to_rfc3339())
    .bind(now.to_rfc3339())
    .bind(now.to_rfc3339())
    .bind(SessionStatus::Running.as_str())
    .bind(initial_user_text)
    .bind(private_dir_id)
    .bind(root_generation_id)
    .bind(initial_user_text)
    .execute(pool)
    .await;
}

pub(crate) async fn end_session(pool: &SqlitePool, session_id: &str, status: SessionStatus) {
    let now: DateTime<Utc> = Utc::now();
    let _ =
        sqlx::query("UPDATE sessions SET ended_at = ?, updated_at = ?, status = ? WHERE id = ?")
            .bind(now.to_rfc3339())
            .bind(now.to_rfc3339())
            .bind(status.as_str())
            .bind(session_id)
            .execute(pool)
            .await;
}

pub(crate) async fn update_session_preview(pool: &SqlitePool, session_id: &str, text: &str) {
    let now: DateTime<Utc> = Utc::now();
    let _ =
        sqlx::query("UPDATE sessions SET last_message_preview = ?, updated_at = ? WHERE id = ?")
            .bind(text.chars().take(240).collect::<String>())
            .bind(now.to_rfc3339())
            .bind(session_id)
            .execute(pool)
            .await;
}

pub(crate) async fn list_sessions(pool: &SqlitePool) -> Result<Vec<SessionSummary>> {
    let rows = sqlx::query(
        r#"
        SELECT id, name, workspace_path, workspace_kind, session_dir, created_at, updated_at,
               started_at, ended_at, status, initial_user_text, last_message_preview,
               metadata_json
        FROM sessions
        ORDER BY updated_at DESC, created_at DESC
        "#,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(session_summary_from_row).collect())
}

#[derive(Debug)]
pub(crate) struct NewEvent<'a> {
    pub session_id: &'a str,
    pub run_id: &'a str,
    pub phase: &'a str,
    pub generation_id: i64,
    pub reboot_depth: i64,
    pub event_type: &'a str,
    pub turn: Option<i64>,
    pub payload: &'a Value,
}

pub(crate) async fn insert_event(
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

#[derive(Debug)]
pub(crate) struct NewChatItem<'a> {
    pub session_id: &'a str,
    pub run_id: &'a str,
    pub source_event_id: Option<i64>,
    pub kind: &'a str,
    pub role: Option<&'a str>,
    pub turn: Option<i64>,
    pub generation_id: i64,
    pub reboot_depth: i64,
    pub phase: &'a str,
    pub content: &'a str,
    pub status: &'a str,
    pub tool_call_id: Option<&'a str>,
    pub stream_kind: Option<&'a str>,
    pub metadata: &'a Value,
}

pub(crate) async fn insert_chat_item(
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

pub(crate) async fn complete_stream_item(
    pool: &SqlitePool,
    item_id: i64,
    source_event_id: i64,
    turn: Option<i64>,
    generation_id: i64,
    reboot_depth: i64,
    phase: &str,
    content: &str,
    metadata: &Value,
) {
    let metadata_json = serde_json::to_string(metadata).unwrap_or_else(|_| "{}".into());
    let _ = sqlx::query(
        "UPDATE chat_items SET content = ?, status = 'complete', source_event_id = COALESCE(source_event_id, ?), turn = COALESCE(turn, ?), generation_id = ?, reboot_depth = ?, phase = ?, metadata_json = ? WHERE id = ?",
    )
    .bind(content)
    .bind(source_event_id)
    .bind(turn)
    .bind(generation_id)
    .bind(reboot_depth)
    .bind(phase)
    .bind(metadata_json)
    .bind(item_id)
    .execute(pool)
    .await;
}

pub(crate) async fn insert_tool_call_start(
    pool: &SqlitePool,
    event: &NewEvent<'_>,
    item_id: i64,
    tool_call_id: &str,
    tool_name: &str,
    args: &Value,
    metadata: &Value,
    start_event_id: i64,
) {
    let now: DateTime<Utc> = Utc::now();
    let args_json = serde_json::to_string(args).unwrap_or_else(|_| "{}".into());
    let metadata_json = serde_json::to_string(metadata).unwrap_or_else(|_| "{}".into());
    let _ = sqlx::query(
        "INSERT INTO tool_calls (session_id, run_id, item_id, tool_call_id, start_event_id, turn, tool_name, args_json, metadata_json, status, started_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'running', ?)",
    )
    .bind(event.session_id)
    .bind(event.run_id)
    .bind(item_id)
    .bind(tool_call_id)
    .bind(start_event_id)
    .bind(event.turn)
    .bind(tool_name)
    .bind(args_json)
    .bind(metadata_json)
    .bind(now.to_rfc3339())
    .execute(pool)
    .await;
}

pub(crate) async fn finish_tool_call(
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

pub(crate) async fn update_tool_call_metadata(
    pool: &SqlitePool,
    session_id: &str,
    tool_call_id: &str,
    tool_name: &str,
    metadata: &Value,
) -> Result<()> {
    let metadata_json = serde_json::to_string(metadata).unwrap_or_else(|_| "{}".into());
    sqlx::query(
        r#"
        UPDATE tool_calls
        SET metadata_json = ?
        WHERE session_id = ?
          AND ((tool_call_id = ? AND ? != '') OR (tool_name = ? AND ? = ''))
        "#,
    )
    .bind(metadata_json)
    .bind(session_id)
    .bind(tool_call_id)
    .bind(tool_call_id)
    .bind(tool_name)
    .bind(tool_call_id)
    .execute(pool)
    .await?;
    Ok(())
}

pub(crate) async fn insert_stream_chunk(
    pool: &SqlitePool,
    item_id: i64,
    session_id: &str,
    run_id: &str,
    source_event_id: i64,
    kind: &str,
    content: &str,
) -> Result<()> {
    let chunk_seq = next_chunk_seq(pool, item_id).await;
    let now: DateTime<Utc> = Utc::now();
    sqlx::query(
        "INSERT INTO stream_chunks (item_id, session_id, run_id, source_event_id, chunk_seq, ts, kind, content) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(item_id)
    .bind(session_id)
    .bind(run_id)
    .bind(source_event_id)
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

pub(crate) async fn get_session(
    pool: &SqlitePool,
    session_id: &str,
) -> Result<Option<SessionSummary>> {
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
    .fetch_optional(pool)
    .await?;
    Ok(row.map(session_summary_from_row))
}

pub(crate) async fn load_chat_timeline(
    pool: &SqlitePool,
    session_id: &str,
    after_seq: Option<i64>,
    limit: i64,
) -> Result<Vec<ChatItemRecord>> {
    let limit = limit.max(1);
    let rows = if let Some(after_seq) = after_seq {
        sqlx::query(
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
        .bind(after_seq)
        .bind(limit)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query(
            r#"
            SELECT latest.id, latest.session_id, latest.run_id, latest.item_seq,
                   latest.source_event_id, latest.ts, latest.kind, latest.role,
                   latest.turn, latest.generation_id, latest.reboot_depth,
                   latest.phase, latest.content, latest.status,
                   latest.tool_call_id, tool_calls.id AS tool_call_db_id,
                   latest.stream_kind, latest.metadata_json
            FROM (
                SELECT *
                FROM chat_items
                WHERE session_id = ?
                ORDER BY item_seq DESC
                LIMIT ?
            ) AS latest
            LEFT JOIN tool_calls ON tool_calls.item_id = latest.id
            ORDER BY latest.item_seq ASC
            "#,
        )
        .bind(session_id)
        .bind(limit)
        .fetch_all(pool)
        .await?
    };
    Ok(rows.into_iter().map(chat_item_from_row).collect())
}

pub(crate) async fn load_chat_timeline_before(
    pool: &SqlitePool,
    session_id: &str,
    before_seq: i64,
    limit: i64,
) -> Result<Vec<ChatItemRecord>> {
    let limit = limit.max(1);
    let rows = sqlx::query(
        r#"
        SELECT older.id, older.session_id, older.run_id, older.item_seq,
               older.source_event_id, older.ts, older.kind, older.role,
               older.turn, older.generation_id, older.reboot_depth,
               older.phase, older.content, older.status,
               older.tool_call_id, tool_calls.id AS tool_call_db_id,
               older.stream_kind, older.metadata_json
        FROM (
            SELECT *
            FROM chat_items
            WHERE session_id = ? AND item_seq < ?
            ORDER BY item_seq DESC
            LIMIT ?
        ) AS older
        LEFT JOIN tool_calls ON tool_calls.item_id = older.id
        ORDER BY older.item_seq ASC
        "#,
    )
    .bind(session_id)
    .bind(before_seq)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(chat_item_from_row).collect())
}

pub(crate) async fn load_chat_timeline_page(
    pool: &SqlitePool,
    session_id: &str,
    page: i64,
    page_size: i64,
) -> Result<ChatTimelinePage> {
    let page = page.max(1);
    let page_size = page_size.clamp(1, 200);
    let offset = (page - 1).saturating_mul(page_size);
    let total: i64 = sqlx::query("SELECT COUNT(*) AS c FROM chat_items WHERE session_id = ?")
        .bind(session_id)
        .fetch_one(pool)
        .await?
        .get("c");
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
        WHERE chat_items.session_id = ?
        ORDER BY chat_items.item_seq ASC
        LIMIT ? OFFSET ?
        "#,
    )
    .bind(session_id)
    .bind(page_size)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    Ok(ChatTimelinePage {
        items: rows.into_iter().map(chat_item_from_row).collect(),
        total,
    })
}

#[derive(Debug, Clone)]
pub(crate) struct ResetFromChatItemResult {
    pub input_text: String,
    pub user_message_index: i64,
    pub previous_preview: String,
}

pub(crate) async fn reset_from_user_chat_item(
    pool: &SqlitePool,
    session_id: &str,
    item_id: i64,
) -> Result<Option<ResetFromChatItemResult>> {
    let Some(target) = sqlx::query(
        r#"
        SELECT id, item_seq, source_event_id, content, metadata_json
        FROM chat_items
        WHERE session_id = ?
          AND id = ?
          AND kind = 'message'
          AND role = 'user'
          AND COALESCE(json_extract(metadata_json, '$.synthetic'), 0) != 1
        "#,
    )
    .bind(session_id)
    .bind(item_id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    let item_seq: i64 = target.get("item_seq");
    let source_event_id: Option<i64> = target.try_get("source_event_id").ok();
    let content: String = target.get("content");
    let input_text = target
        .try_get::<String, _>("metadata_json")
        .ok()
        .and_then(|metadata| serde_json::from_str::<Value>(&metadata).ok())
        .and_then(|metadata| metadata.get("input").and_then(user_content_text_from_value))
        .unwrap_or(content);

    let user_message_index: i64 = sqlx::query(
        r#"
        SELECT COUNT(*) AS c
        FROM chat_items
        WHERE session_id = ?
          AND kind = 'message'
          AND role = 'user'
          AND item_seq <= ?
          AND COALESCE(json_extract(metadata_json, '$.synthetic'), 0) != 1
        "#,
    )
    .bind(session_id)
    .bind(item_seq)
    .fetch_one(pool)
    .await?
    .get("c");
    if user_message_index <= 0 {
        bail!("target chat item is not a user message");
    }

    let previous_preview = sqlx::query(
        r#"
        SELECT content
        FROM chat_items
        WHERE session_id = ?
          AND kind = 'message'
          AND role = 'user'
          AND item_seq < ?
          AND COALESCE(json_extract(metadata_json, '$.synthetic'), 0) != 1
        ORDER BY item_seq DESC
        LIMIT 1
        "#,
    )
    .bind(session_id)
    .bind(item_seq)
    .fetch_optional(pool)
    .await?
    .map(|row| row.get::<String, _>("content"))
    .unwrap_or_default();

    let event_seq = if let Some(source_event_id) = source_event_id {
        sqlx::query("SELECT event_seq FROM events WHERE id = ? AND session_id = ?")
            .bind(source_event_id)
            .bind(session_id)
            .fetch_optional(pool)
            .await?
            .map(|row| row.get::<i64, _>("event_seq"))
    } else {
        None
    };

    sqlx::query(
        r#"
        DELETE FROM stream_chunks
        WHERE session_id = ?
          AND item_id IN (
              SELECT id FROM chat_items WHERE session_id = ? AND item_seq >= ?
          )
        "#,
    )
    .bind(session_id)
    .bind(session_id)
    .bind(item_seq)
    .execute(pool)
    .await
    .context("failed to delete reset stream chunks")?;

    sqlx::query(
        r#"
        DELETE FROM tool_calls
        WHERE session_id = ?
          AND item_id IN (
              SELECT id FROM chat_items WHERE session_id = ? AND item_seq >= ?
          )
        "#,
    )
    .bind(session_id)
    .bind(session_id)
    .bind(item_seq)
    .execute(pool)
    .await
    .context("failed to delete reset tool calls")?;

    sqlx::query("DELETE FROM chat_items WHERE session_id = ? AND item_seq >= ?")
        .bind(session_id)
        .bind(item_seq)
        .execute(pool)
        .await
        .context("failed to delete reset chat items")?;

    if let Some(event_seq) = event_seq {
        sqlx::query("DELETE FROM events WHERE session_id = ? AND event_seq >= ?")
            .bind(session_id)
            .bind(event_seq)
            .execute(pool)
            .await
            .context("failed to delete reset events")?;
    }

    let now: DateTime<Utc> = Utc::now();
    sqlx::query(
        "UPDATE sessions SET status = 'ready', ended_at = NULL, last_message_preview = ?, updated_at = ? WHERE id = ?",
    )
    .bind(previous_preview.chars().take(240).collect::<String>())
    .bind(now.to_rfc3339())
    .bind(session_id)
    .execute(pool)
    .await
    .context("failed to update reset session preview")?;

    Ok(Some(ResetFromChatItemResult {
        input_text,
        user_message_index,
        previous_preview,
    }))
}

pub(crate) async fn load_tool_call(
    pool: &SqlitePool,
    tool_call_id: i64,
) -> Result<Option<ToolCallRecord>> {
    let row = sqlx::query(
        r#"
        SELECT id, session_id, run_id, item_id, tool_call_id, start_event_id, result_event_id,
               turn, tool_name, args_json, metadata_json, result_text, status, started_at, finished_at
        FROM tool_calls WHERE id = ?
        "#,
    )
    .bind(tool_call_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(tool_call_from_row))
}

pub(crate) async fn load_stream_chunks(
    pool: &SqlitePool,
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
    .fetch_all(pool)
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
        workspace_kind: WorkspaceKind::from_str(
            &row.try_get::<String, _>("workspace_kind")
                .unwrap_or_else(|_| "managed".to_string()),
        ),
        session_dir: row.try_get("session_dir").unwrap_or_default(),
        created_at: row.try_get("created_at").unwrap_or_default(),
        updated_at: row.try_get("updated_at").unwrap_or_default(),
        started_at: row.try_get("started_at").unwrap_or_default(),
        ended_at: row.try_get("ended_at").ok(),
        status: SessionStatus::from_str(&row.try_get::<String, _>("status").unwrap_or_default()),
        current_model_id: String::new(),
        initial_user_text: row.try_get("initial_user_text").unwrap_or_default(),
        last_message_preview: row.try_get("last_message_preview").unwrap_or_default(),
        metadata: metadata_json
            .as_deref()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .unwrap_or_else(|| serde_json::json!({})),
    }
}

fn tool_call_from_row(row: sqlx::sqlite::SqliteRow) -> ToolCallRecord {
    let args_json: String = row.get("args_json");
    let metadata_json: String = row
        .try_get("metadata_json")
        .unwrap_or_else(|_| "{}".to_string());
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
        metadata: serde_json::from_str(&metadata_json).unwrap_or_else(|_| serde_json::json!({})),
        result_text: row.try_get("result_text").ok(),
        status: row.get("status"),
        started_at: row.get("started_at"),
        finished_at: row.try_get("finished_at").ok(),
    }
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
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "ALTER TABLE sessions ADD COLUMN {name} {ty}"
            )))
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
            sqlx::query(sqlx::AssertSqlSafe(format!("DROP TABLE IF EXISTS {table}")))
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
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!("PRAGMA table_info({table})")))
        .fetch_all(pool)
        .await?;
    Ok(rows
        .iter()
        .any(|row| row.get::<String, _>("name") == column))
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
