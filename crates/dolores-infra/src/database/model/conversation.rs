use base64::Engine;
use chrono::{DateTime, Utc};
use rig_core::completion::{AssistantContent, Message};
use rig_core::message::{Text, UserContent};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Encode, Row, Sqlite, SqlitePool, Type};
use std::borrow::Borrow;
use std::collections::HashMap;
use std::fmt::Display;
use std::str::FromStr;
use strum::{AsRefStr, EnumString};

use crate::database::model::Table;

type ContextEpoch = i64;

/// Single source of truth for the `messages` table name.
///
/// Used by both the runtime schema bootstrap (`create_schema`) and any
/// caller (e.g. the `search_conversation` tool) that wants to emit
/// schema-aware help text without copy-pasting the literal "messages".
pub const MESSAGES_TABLE_NAME: &'static str = "messages";

/// Single source of truth for the `messages` CREATE TABLE statement.
///
/// Kept as a `const &str` (rather than a `format!` or concat) so that
/// `sqlx::query` can prepare it at compile time when SQLX_OFFLINE is
/// available, and so that the `search_conversation` tool can splice
/// it into its schema description verbatim. Editing this string is
/// the *only* place where the column list lives — keep it in sync with
/// the columns read/written by `find_by_id`/`upsert` and the rest of
/// `database::crud::conversation`.
pub const MESSAGES_SCHEMA_SQL: &'static str = r#"
CREATE TABLE IF NOT EXISTS messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ts TEXT NOT NULL,
    epoch INTEGER NOT NULL DEFAULT 0,
    run_id TEXT NOT NULL CHECK (length(run_id) > 0),
    message_json TEXT NOT NULL,
    message_type TEXT NOT NULL,
    user_content_type TEXT,
    assistant_content_type TEXT,
    synthetic_by TEXT,
    is_final_response INTEGER,
    ext_data TEXT
);
"#;

/// Single source of truth for the `message_media` table name.
pub const MESSAGE_MEDIA_TABLE_NAME: &'static str = "message_media";

/// Single source of truth for the `message_media` CREATE TABLE statement.
///
/// Stores inline media bytes (originally `DocumentSourceKind::Base64`/`Raw`
/// payloads) that have been externalized out of `messages.message_json` so
/// that table stays small and cheap to scan/search. `conversation_id` is a
/// soft reference to `messages.id` (no `FOREIGN KEY` constraint — SQLite FK
/// enforcement isn't enabled on this connection — cleaned up manually by
/// `ConversationData::delete`), kept nullable because a row is inserted
/// *before* the owning message row exists (see `ConversationData::upsert`).
pub const MESSAGE_MEDIA_SCHEMA_SQL: &'static str = r#"
CREATE TABLE IF NOT EXISTS message_media (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    conversation_id INTEGER,
    data BLOB NOT NULL
);
"#;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ConversationData {
    pub id: i64,
    pub ts: DateTime<Utc>,
    // 一个Agent的Context可能有很多纪元，都是这个Agent的历史，所以需要用epoch区分
    // 恢复Context的时候需要查找最新的epoch进行恢复
    pub epoch: ContextEpoch,
    pub run_id: String,
    pub message: Message,
    pub message_type: MessageType,
    pub user_content_type: Option<UserContentType>,
    pub assistant_content_type: Option<AssistantContentType>,
    pub synthetic_by: Option<String>,
    pub is_final_response: bool,
    // 比如调用一些工具：command的时候将stdout file路径存储，这样界面可以异步读取，就可以看到命令执行的过程了
    pub ext_data: Option<Value>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ConversationMediaData {
    pub id: i64,
    pub conversation_id: Option<i64>,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, Deserialize, Serialize, AsRefStr, EnumString, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum MessageType {
    System,
    User,
    Assistant,
}

#[derive(Clone, Debug, Deserialize, Serialize, AsRefStr, EnumString, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum UserContentType {
    Text,
    ToolResult,
    Image,
    Audio,
    Video,
    Document,
}

#[derive(Clone, Debug, Deserialize, Serialize, AsRefStr, EnumString, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum AssistantContentType {
    Text,
    ToolCall,
    Reasoning,
    Image,
}

impl ConversationData {
    /// Patches the only columns that are allowed to change after a message
    /// row already exists — `is_final_response` and `ext_data` — leaving
    /// `message_json`/`ts`/`epoch`/classification columns exactly as they
    /// were first written. Errors if `self.id` doesn't match any row, since
    /// that indicates a caller bug rather than something safe to ignore.
    async fn update_mutable_fields(&self, pool: &SqlitePool) -> anyhow::Result<i64> {
        let ext_data_json = self
            .ext_data
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let result =
            sqlx::query("UPDATE messages SET is_final_response = ?, ext_data = ? WHERE id = ?")
                .bind(self.is_final_response)
                .bind(ext_data_json)
                .bind(self.id)
                .execute(pool)
                .await?;
        if result.rows_affected() == 0 {
            anyhow::bail!(
                "cannot update conversation record {}: no such row (message content is immutable, so it can't be inserted this way)",
                self.id
            );
        }
        Ok(self.id)
    }

    pub fn from_message(
        ts: DateTime<Utc>,
        epoch: ContextEpoch,
        run_id: impl Into<String>,
        message: Message,
        synthetic_by: Option<String>,
        is_final_response: bool,
        ext_data: Option<Value>,
    ) -> Self {
        let (message_type, user_content_type, assistant_content_type) = classify_message(&message);
        Self {
            id: 0,
            ts,
            epoch,
            run_id: run_id.into(),
            message,
            message_type,
            user_content_type,
            assistant_content_type,
            synthetic_by,
            is_final_response,
            ext_data,
        }
    }
}

impl Table for ConversationData {
    type PrimaryKey = i64;

    fn table_name() -> &'static str {
        MESSAGES_TABLE_NAME
    }

    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query(MESSAGES_SCHEMA_SQL).execute(pool).await?;
        migrate_messages_run_id(pool).await?;
        sqlx::query(
            r#"
            CREATE INDEX IF NOT EXISTS idx_messages_run_id_id
            ON messages(run_id, id)
            "#,
        )
        .execute(pool)
        .await?;
        Ok(())
    }

    /// A message's content (`message_json` and the classification columns
    /// derived from it) is write-once: once a row exists, `upsert` will
    /// never touch it again, no matter what `self.message` currently holds.
    /// Only the handful of fields that legitimately change after creation —
    /// `is_final_response` (flipped once the final answer is known) and
    /// `ext_data` (e.g. a tool backfilling a stdout file path as it runs) —
    /// can be patched on an existing row, via `update_mutable_fields`.
    ///
    /// This also means media is only ever stripped/inserted into
    /// `message_media` on the initial insert, so re-`upsert`-ing an
    /// already-persisted record can never create a duplicate copy of its
    /// media.
    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
        if self.id != 0 {
            return self.update_mutable_fields(pool).await;
        }
        crate::run_id::validate_runtime_run_id(&self.run_id)?;

        // Externalize inline media (base64 images/audio/video/documents) out
        // of `message_json` before we ever serialize it, so the `messages`
        // table stays small and cheap to scan. See `strip_media`.
        let mut message_value = serde_json::to_value(&self.message)?;
        let mut media_blobs = Vec::new();
        strip_media(&mut message_value, &mut media_blobs)?;
        let mut media_ids = Vec::with_capacity(media_blobs.len());
        for data in media_blobs {
            let media = ConversationMediaData {
                id: 0,
                conversation_id: None,
                data,
            };
            media_ids.push(media.upsert(pool).await?);
        }
        resolve_media_refs(&mut message_value, &media_ids);
        let message_json = serde_json::to_string(&message_value)?;
        let ext_data_json = self
            .ext_data
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let id: i64 = sqlx::query_scalar(
            r#"
            INSERT INTO messages (id, ts, epoch, run_id, message_json, message_type, user_content_type, assistant_content_type, synthetic_by, is_final_response, ext_data)
            VALUES (NULL, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            RETURNING id
            "#,
        )
        .bind(self.ts.to_rfc3339())
        .bind(self.epoch as i64)
        .bind(&self.run_id)
        .bind(message_json)
        .bind(self.message_type.as_ref())
        .bind(
            self.user_content_type
                .as_ref()
                .map(|value| value.as_ref()),
        )
        .bind(
            self.assistant_content_type
                .as_ref()
                .map(|value| value.as_ref()),
        )
        .bind(self.synthetic_by.as_ref())
        .bind(self.is_final_response)
        .bind(ext_data_json)
        .fetch_one(pool)
        .await?;
        let id = id.max(0);
        if !media_ids.is_empty() {
            ConversationMediaData::set_conversation_id(pool, &media_ids, id).await?;
        }
        Ok(id)
    }

    async fn find_by_id<Q>(pool: &SqlitePool, id: &Q) -> anyhow::Result<Self>
    where
        Self::PrimaryKey: Borrow<Q>,
        Q: ?Sized + Sync + Display,
        for<'q> &'q Q: sqlx::Encode<'q, sqlx::Sqlite> + sqlx::Type<sqlx::Sqlite>,
    {
        let row = sqlx::query(
            r#"
            SELECT id, ts, epoch, run_id, message_json, message_type, user_content_type, assistant_content_type, synthetic_by, is_final_response, ext_data
            FROM messages
            WHERE id = ?
            "#,
        )
            .bind(id)
            .fetch_one(pool)
            .await?;
        let mut rows = rows_to_conversation_data(pool, vec![row]).await?;
        rows.pop()
            .ok_or_else(|| anyhow::anyhow!("failed to decode conversation row for id {id}"))
    }

    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        if self.id == 0 {
            anyhow::bail!("conversation record id must be set to delete");
        }
        ConversationMediaData::delete_by_conversation_id(pool, self.id).await?;
        sqlx::query("DELETE FROM messages WHERE id = ?")
            .bind(self.id)
            .execute(pool)
            .await?;
        Ok(())
    }
}

/// Decodes a batch of `messages` rows into `ConversationData`, restoring any
/// externalized media in one shared round-trip instead of one query per row.
///
/// pub so `database::crud::conversation` can build `ConversationData`
/// values from ad-hoc queries (e.g. filtering by epoch) without duplicating
/// the row-mapping/media-hydration logic.
pub async fn rows_to_conversation_data(
    pool: &SqlitePool,
    rows: Vec<sqlx::sqlite::SqliteRow>,
) -> anyhow::Result<Vec<ConversationData>> {
    let mut media_ids: Vec<i64> = Vec::new();
    for row in &rows {
        let message_json: String = row.try_get("message_json")?;
        media_ids.extend(media_ids_in_message_json(&message_json));
    }
    media_ids.sort_unstable();
    media_ids.dedup();
    let media = if media_ids.is_empty() {
        HashMap::new()
    } else {
        ConversationMediaData::find_by_ids(pool, &media_ids).await?
    };
    rows.into_iter()
        .map(|row| row_to_conversation_data(row, &media))
        .collect()
}

fn row_to_conversation_data(
    row: sqlx::sqlite::SqliteRow,
    media: &HashMap<i64, Vec<u8>>,
) -> anyhow::Result<ConversationData> {
    let message_json: String = row.get("message_json");
    let mut message_value: Value =
        serde_json::from_str(&message_json).map_err(|err| anyhow::anyhow!("{err}"))?;
    restore_media(&mut message_value, media)?;
    migrate_rig_041_message_value(&mut message_value);
    let message: Message =
        serde_json::from_value(message_value).map_err(|err| anyhow::anyhow!("{err}"))?;
    Ok(ConversationData {
        id: row.try_get::<i64, _>("id").unwrap_or(0).max(0),
        ts: row
            .get::<String, _>("ts")
            .parse()
            .unwrap_or_else(|_| Utc::now()),
        epoch: row.try_get::<i64, _>("epoch").unwrap_or(0).max(0),
        run_id: row.try_get("run_id")?,
        message,
        message_type: parse_enum(row.get::<String, _>("message_type"), MessageType::User),
        user_content_type: row
            .try_get::<Option<String>, _>("user_content_type")
            .ok()
            .flatten()
            .map(|value| parse_enum(value, UserContentType::Text)),
        assistant_content_type: row
            .try_get::<Option<String>, _>("assistant_content_type")
            .ok()
            .flatten()
            .map(|value| parse_enum(value, AssistantContentType::Text)),
        synthetic_by: row
            .try_get::<Option<String>, _>("synthetic_by")
            .ok()
            .flatten(),
        is_final_response: row
            .try_get::<i64, _>("is_final_response")
            .map(|value| value != 0)
            .unwrap_or(true),
        ext_data: row
            .try_get::<Option<String>, _>("ext_data")
            .ok()
            .flatten()
            .and_then(|value| serde_json::from_str(&value).ok()),
    })
}

/// Lift Rig 0.41's tagless assistant blocks and legacy tool IDs in memory.
/// The stored JSON stays untouched, so this adapter can be removed with old-history support.
fn migrate_rig_041_message_value(message: &mut Value) {
    let Some(message) = message.as_object_mut() else {
        return;
    };
    let role = message
        .get("role")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let Some(content) = message.get_mut("content") else {
        return;
    };
    match role.as_deref() {
        Some("assistant") => {
            migrate_rig_041_assistant_content(content);
            migrate_rig_045_content(content, true);
        }
        Some("user") => migrate_rig_041_user_content_value(content),
        _ => {}
    }
    message.remove("id");
}

fn migrate_rig_041_assistant_content(content: &mut Value) {
    let Some(content) = content.as_array_mut() else {
        return;
    };
    for item in content {
        let Some(item) = item.as_object_mut() else {
            continue;
        };
        let current_type = item.get("type").and_then(Value::as_str);
        let is_current = matches!(
            current_type,
            Some("text" | "toolcall" | "reasoning" | "image")
        );
        if is_current {
            continue;
        }

        let legacy_type = if item.contains_key("function") {
            "toolcall"
        } else if item.contains_key("text") {
            "text"
        } else if item.contains_key("data") {
            "image"
        } else if item.contains_key("content") {
            "reasoning"
        } else {
            continue;
        };
        item.insert("type".to_string(), Value::String(legacy_type.to_string()));
        match legacy_type {
            "toolcall" => migrate_rig_041_tool_identity(item, "id", false),
            "text" => move_flattened_additional_params(item, &["type", "text"]),
            "image" => {
                move_flattened_additional_params(item, &["type", "data", "media_type", "detail"])
            }
            "reasoning" => {}
            _ => unreachable!(),
        }
    }
}

pub(super) fn migrate_rig_041_user_content_value(content: &mut Value) {
    let Some(content) = content.as_array_mut() else {
        return;
    };
    for item in content.iter_mut() {
        let Some(item) = item.as_object_mut() else {
            continue;
        };
        if item.get("type").and_then(Value::as_str) != Some("toolresult")
            || item.contains_key("call")
            || !item.contains_key("id")
        {
            continue;
        }
        migrate_rig_041_tool_identity(item, "call", true);
        let Some(result_content) = item.get_mut("content").and_then(Value::as_array_mut) else {
            continue;
        };
        for result_item in result_content {
            let Some(result_item) = result_item.as_object_mut() else {
                continue;
            };
            match result_item.get("type").and_then(Value::as_str) {
                Some("text") => move_flattened_additional_params(result_item, &["type", "text"]),
                Some("image") => move_flattened_additional_params(
                    result_item,
                    &["type", "data", "media_type", "detail"],
                ),
                _ => {}
            }
        }
    }
    for item in content {
        migrate_rig_045_item(item, false);
    }
}

/// Read-only adapter for persisted pre-0.45 records. Stored bytes stay immutable.
fn migrate_rig_045_content(content: &mut Value, assistant: bool) {
    if let Some(content) = content.as_array_mut() {
        for item in content {
            migrate_rig_045_item(item, assistant);
        }
    }
}
fn migrate_rig_045_item(item: &mut Value, assistant: bool) {
    let original = item.clone();
    let kind = item
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let Some(object) = item.as_object_mut() else {
        return;
    };
    if kind == "toolcall" || kind == "toolresult" {
        let field = if kind == "toolcall" { "id" } else { "call" };
        if let Some(id) = object.get(field).and_then(Value::as_str).map(str::to_owned) {
            object.insert(
                field.into(),
                json!({"provider": if id.is_empty() { "legacy_missing_id" } else { &id }}),
            );
        }
        if kind == "toolresult" {
            object.entry("is_error").or_insert(json!(false));
            if object
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .is_empty()
            {
                object.insert("name".into(), json!("legacy_unknown_tool"));
            }
            if let Some(content) = object.get_mut("content") {
                migrate_rig_045_content(content, false);
            }
        }
    }
    if kind == "reasoning" && !object.contains_key("text") {
        let text = object
            .get("content")
            .and_then(Value::as_array)
            .map(|parts| {
                parts
                    .iter()
                    .filter_map(|part| part.get("text").or_else(|| part.get("summary")))
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        object.insert("text".into(), json!(text));
        object.entry("redacted").or_insert(json!(false));
    }
    if assistant
        && !object.contains_key("native")
        && (object.contains_key("provider")
            || object.contains_key("additional_params")
            || kind == "reasoning" && original.get("content").is_some())
    {
        if let Ok(block) = serde_json::from_value::<AssistantContent>(item.clone()) {
            let mut native = original;
            if kind == "toolcall"
                && let Some(id) = native.pointer("/provider/item_id").cloned()
            {
                native["id"] = id;
            }
            if let Some(extra) = native
                .get("additional_params")
                .and_then(Value::as_object)
                .cloned()
            {
                native.as_object_mut().unwrap().extend(extra);
            }
            *item = serde_json::to_value(block.with_native(native))
                .expect("assistant block is serializable");
        }
    }
}

fn migrate_rig_041_tool_identity(
    item: &mut serde_json::Map<String, Value>,
    id_field: &str,
    needs_name: bool,
) {
    let old_id = item
        .remove("id")
        .and_then(|value| value.as_str().map(str::to_owned));
    let call_id = item
        .remove("call_id")
        .and_then(|value| value.as_str().map(str::to_owned))
        .filter(|value| !value.is_empty());
    let Some(old_id) = old_id.filter(|value| !value.is_empty()) else {
        return;
    };
    let correlation_id = call_id.clone().unwrap_or_else(|| old_id.clone());
    let has_distinct_item_id = call_id.is_some() && old_id != correlation_id;
    item.insert(id_field.to_string(), Value::String(correlation_id.clone()));

    let mut provider = serde_json::Map::new();
    provider.insert("call_id".to_string(), Value::String(correlation_id));
    if has_distinct_item_id {
        provider.insert("item_id".to_string(), Value::String(old_id));
    }
    item.insert("provider".to_string(), Value::Object(provider));
    if needs_name {
        item.entry("name".to_string())
            .or_insert_with(|| Value::String(String::new()));
    }
}

fn move_flattened_additional_params(
    item: &mut serde_json::Map<String, Value>,
    known_fields: &[&str],
) {
    let extra_keys = item
        .keys()
        .filter(|key| !known_fields.contains(&key.as_str()) && key.as_str() != "additional_params")
        .cloned()
        .collect::<Vec<_>>();
    if extra_keys.is_empty() {
        return;
    }
    let mut additional_params = serde_json::Map::new();
    for key in extra_keys {
        if let Some(value) = item.remove(&key) {
            additional_params.insert(key, value);
        }
    }
    item.insert(
        "additional_params".to_string(),
        Value::Object(additional_params),
    );
}

async fn migrate_messages_run_id(pool: &SqlitePool) -> anyhow::Result<()> {
    let columns = sqlx::query("PRAGMA table_info(messages)")
        .fetch_all(pool)
        .await?;
    let run_id_column = columns.iter().find(|row| {
        row.try_get::<String, _>("name")
            .is_ok_and(|name| name == "run_id")
    });
    let is_target_schema = run_id_column.is_some_and(|row| {
        let required = row.try_get::<i64, _>("notnull").unwrap_or_default() == 1;
        let has_default = row
            .try_get::<Option<String>, _>("dflt_value")
            .ok()
            .flatten()
            .is_some();
        required && !has_default
    });
    if is_target_schema {
        return Ok(());
    }

    let has_run_id = run_id_column.is_some();
    let mut transaction = pool.begin().await?;
    sqlx::query("DROP TABLE IF EXISTS messages_run_id_migration")
        .execute(&mut *transaction)
        .await?;
    let create_migration_table_sql = MESSAGES_SCHEMA_SQL.replace(
        "CREATE TABLE IF NOT EXISTS messages",
        "CREATE TABLE messages_run_id_migration",
    );
    sqlx::query(sqlx::AssertSqlSafe(create_migration_table_sql))
        .execute(&mut *transaction)
        .await?;
    let copy_sql = if has_run_id {
        r#"
        INSERT INTO messages_run_id_migration
            (id, ts, epoch, run_id, message_json, message_type, user_content_type,
             assistant_content_type, synthetic_by, is_final_response, ext_data)
        SELECT id, ts, epoch,
               CASE WHEN run_id IS NULL OR trim(run_id) = '' THEN ? ELSE run_id END,
               message_json, message_type, user_content_type, assistant_content_type,
               synthetic_by, is_final_response, ext_data
        FROM messages
        "#
    } else {
        r#"
        INSERT INTO messages_run_id_migration
            (id, ts, epoch, run_id, message_json, message_type, user_content_type,
             assistant_content_type, synthetic_by, is_final_response, ext_data)
        SELECT id, ts, epoch, ?, message_json, message_type, user_content_type,
               assistant_content_type, synthetic_by, is_final_response, ext_data
        FROM messages
        "#
    };
    sqlx::query(copy_sql)
        .bind(crate::run_id::LEGACY_UNASSIGNED_RUN_ID)
        .execute(&mut *transaction)
        .await?;
    sqlx::query("DROP TABLE messages")
        .execute(&mut *transaction)
        .await?;
    sqlx::query("ALTER TABLE messages_run_id_migration RENAME TO messages")
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(())
}

fn parse_enum<T>(value: String, default: T) -> T
where
    T: FromStr,
{
    value.trim().parse().unwrap_or(default)
}

fn classify_message(
    message: &Message,
) -> (
    MessageType,
    Option<UserContentType>,
    Option<AssistantContentType>,
) {
    match message {
        Message::System { .. } => (MessageType::System, None, None),
        Message::User { content, .. } => {
            let user_type = content
                .iter()
                .find_map(|item| match item {
                    UserContent::Text(_) => Some(UserContentType::Text),
                    UserContent::ToolResult(_) => Some(UserContentType::ToolResult),
                    UserContent::Image(_) => Some(UserContentType::Image),
                    UserContent::Audio(_) => Some(UserContentType::Audio),
                    UserContent::Video(_) => Some(UserContentType::Video),
                    UserContent::Document(_) => Some(UserContentType::Document),
                })
                .unwrap_or(UserContentType::Text);
            (MessageType::User, Some(user_type), None)
        }
        Message::Assistant(rig_core::message::AssistantMessage { content, .. }) => {
            let assistant_type = content.iter().find_map(|item| match item {
                AssistantContent::Text(Text { .. }) => Some(AssistantContentType::Text),
                AssistantContent::ToolCall(_) => Some(AssistantContentType::ToolCall),
                AssistantContent::Reasoning(_) => Some(AssistantContentType::Reasoning),
                AssistantContent::Image(_) => Some(AssistantContentType::Image),
                _ => None,
            });
            (
                MessageType::Assistant,
                None,
                assistant_type.or(Some(AssistantContentType::Text)),
            )
        }
    }
}

impl Table for ConversationMediaData {
    type PrimaryKey = i64;

    fn table_name() -> &'static str {
        MESSAGE_MEDIA_TABLE_NAME
    }

    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query(MESSAGE_MEDIA_SCHEMA_SQL).execute(pool).await?;
        Ok(())
    }

    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
        let id_param = if self.id == 0 { None } else { Some(self.id) };
        let id: i64 = sqlx::query_scalar(
            r#"
            INSERT INTO message_media (id, conversation_id, data)
            VALUES (?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                conversation_id = excluded.conversation_id,
                data = excluded.data
            RETURNING id
            "#,
        )
        .bind(id_param)
        .bind(self.conversation_id)
        .bind(&self.data)
        .fetch_one(pool)
        .await?;
        Ok(id.max(0))
    }

    async fn find_by_id<Q>(pool: &SqlitePool, id: &Q) -> anyhow::Result<Self>
    where
        Self::PrimaryKey: Borrow<Q>,
        Q: ?Sized + Sync + Display,
        for<'q> &'q Q: Encode<'q, Sqlite> + Type<Sqlite>,
    {
        let row = sqlx::query("SELECT id, conversation_id, data FROM message_media WHERE id = ?")
            .bind(id)
            .fetch_one(pool)
            .await?;
        Ok(Self {
            id: row.try_get::<i64, _>("id")?,
            conversation_id: row.try_get::<Option<i64>, _>("conversation_id")?,
            data: row.try_get::<Vec<u8>, _>("data")?,
        })
    }

    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        if self.id == 0 {
            anyhow::bail!("media record id must be set to delete");
        }
        sqlx::query("DELETE FROM message_media WHERE id = ?")
            .bind(self.id)
            .execute(pool)
            .await?;
        Ok(())
    }
}

/// Sentinel `type` tag used in place of a real `DocumentSourceKind` once its
/// bytes have been externalized into `message_media`. Chosen so it can never
/// collide with the real tags (`url` | `base64` | `fileId` | `raw` | `string`
/// | `unknown`), meaning a stripped `message_json` can't accidentally
/// round-trip through `serde_json::from_value::<Message>` without first
/// going through `restore_media`.
const MEDIA_REF_TAG: &str = "media_ref";

/// Recursively walks a serialized `Message` tree looking for
/// `DocumentSourceKind::Base64`/`Raw` leaves — i.e. plain
/// `{"type": "base64" | "raw", "value": ...}` objects — and replaces each
/// one in place with `{"type": "media_ref", "media_index": N}`, pushing the
/// decoded bytes onto `out` at index `N`.
///
/// The temporary `media_index` (a position into `out`) gets rewritten to the
/// real database `data_id` by `resolve_media_refs` once the rows have
/// actually been inserted — we can't know the ids up front.
fn strip_media(value: &mut Value, out: &mut Vec<Vec<u8>>) -> anyhow::Result<()> {
    if let Value::Object(map) = value {
        if let Some(bytes) = extract_media_bytes(map)? {
            let index = out.len();
            out.push(bytes);
            *value = json!({ "type": MEDIA_REF_TAG, "media_index": index });
            return Ok(());
        }
    }
    match value {
        Value::Object(map) => {
            for child in map.values_mut() {
                strip_media(child, out)?;
            }
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                strip_media(item, out)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// If `map` is exactly a `{"type": "base64" | "raw", "value": ...}` leaf,
/// decodes and returns its bytes. Any other shape (including the outer
/// `UserContent`/`AssistantContent` wrappers, which carry extra sibling
/// keys) returns `None` untouched.
fn extract_media_bytes(map: &serde_json::Map<String, Value>) -> anyhow::Result<Option<Vec<u8>>> {
    if map.len() != 2 {
        return Ok(None);
    }
    let Some(Value::String(tag)) = map.get("type") else {
        return Ok(None);
    };
    let Some(value_node) = map.get("value") else {
        return Ok(None);
    };
    match tag.as_str() {
        "base64" => {
            let Value::String(encoded) = value_node else {
                return Ok(None);
            };
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(encoded.trim())
                .map_err(|err| anyhow::anyhow!("invalid base64 media payload: {err}"))?;
            Ok(Some(bytes))
        }
        "raw" => {
            let bytes: Vec<u8> = serde_json::from_value(value_node.clone())?;
            Ok(Some(bytes))
        }
        _ => Ok(None),
    }
}

/// Rewrites every `{"type": "media_ref", "media_index": N}` placeholder left
/// by `strip_media` into its final `{"type": "media_ref", "data_id": id}`
/// form, where `id = media_ids[N]`. Silently leaves malformed/out-of-range
/// placeholders alone rather than failing the whole write — they simply
/// won't be restorable, which is preferable to losing the rest of the
/// message.
fn resolve_media_refs(value: &mut Value, media_ids: &[i64]) {
    match value {
        Value::Object(map) => {
            let index = map
                .get("type")
                .and_then(Value::as_str)
                .filter(|tag| *tag == MEDIA_REF_TAG)
                .and_then(|_| map.get("media_index"))
                .and_then(Value::as_u64);
            if let Some(index) = index {
                if let Some(&data_id) = media_ids.get(index as usize) {
                    *value = json!({ "type": MEDIA_REF_TAG, "data_id": data_id });
                    return;
                }
            }
            for child in map.values_mut() {
                resolve_media_refs(child, media_ids);
            }
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                resolve_media_refs(item, media_ids);
            }
        }
        _ => {}
    }
}

/// If `map` is a resolved `{"type": "media_ref", "data_id": N}` marker left
/// by `resolve_media_refs`, returns `N`.
fn media_ref_data_id(map: &serde_json::Map<String, Value>) -> Option<i64> {
    if map.len() != 2 {
        return None;
    }
    let tag = map.get("type")?.as_str()?;
    if tag != MEDIA_REF_TAG {
        return None;
    }
    map.get("data_id")?.as_i64()
}

/// Collects every `data_id` referenced by `media_ref` markers in a raw
/// `message_json` string, without fully deserializing it into a `Message`.
/// Used up front to figure out which `message_media` rows need batch
/// fetching before `restore_media` can run.
fn media_ids_in_message_json(message_json: &str) -> Vec<i64> {
    let Ok(value) = serde_json::from_str::<Value>(message_json) else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    collect_media_refs(&value, &mut ids);
    ids
}

fn collect_media_refs(value: &Value, out: &mut Vec<i64>) {
    match value {
        Value::Object(map) => {
            if let Some(id) = media_ref_data_id(map) {
                out.push(id);
                return;
            }
            for child in map.values() {
                collect_media_refs(child, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_media_refs(item, out);
            }
        }
        _ => {}
    }
}

/// Reverse of `strip_media`: replaces every resolved `media_ref` marker with
/// the original `{"type": "base64", "value": <encoded>}` shape, looking up
/// bytes from a pre-fetched `media` map (see `rows_to_conversation_data`).
/// Errors if a marker references an id that wasn't found — that indicates
/// data loss (e.g. an orphaned/deleted media row) rather than something
/// safe to silently paper over.
fn restore_media(value: &mut Value, media: &HashMap<i64, Vec<u8>>) -> anyhow::Result<()> {
    match value {
        Value::Object(map) => {
            if let Some(id) = media_ref_data_id(map) {
                let bytes = media
                    .get(&id)
                    .ok_or_else(|| anyhow::anyhow!("missing message_media row for data_id {id}"))?;
                let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
                *value = json!({ "type": "base64", "value": encoded });
                return Ok(());
            }
            for child in map.values_mut() {
                restore_media(child, media)?;
            }
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                restore_media(item, media)?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::crud::open_sqlite_pool;
    use rig_core::message::{
        DocumentSourceKind, Image, ToolCall, ToolFunction, ToolResultContent, UserContent,
    };

    async fn test_pool(dir: &std::path::Path) -> SqlitePool {
        let pool = open_sqlite_pool(&dir.join("session.sqlite")).await.unwrap();
        ConversationData::create_schema(&pool).await.unwrap();
        ConversationMediaData::create_schema(&pool).await.unwrap();
        pool
    }

    fn image_message(base64_data: &str) -> Message {
        Message::User {
            content: vec![UserContent::Image(Image {
                data: DocumentSourceKind::Base64(base64_data.to_string()),
                media_type: None,
                detail: None,
                native: None,
            })],
        }
    }

    /// Extracts the `DocumentSourceKind::Base64` payload from a single-item image message.
    fn image_base64(message: &Message) -> String {
        let Message::User { content } = message else {
            panic!("expected a user message, got {message:?}");
        };
        let Some(UserContent::Image(image)) = content.first() else {
            panic!("expected image content, got {content:?}");
        };
        match &image.data {
            DocumentSourceKind::Base64(data) => data.clone(),
            other => panic!("expected base64 image data, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn fresh_schema_requires_run_id_without_a_default() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let columns = sqlx::query("PRAGMA table_info(messages)")
            .fetch_all(&pool)
            .await
            .unwrap();
        let run_id = columns
            .iter()
            .find(|row| row.get::<String, _>("name") == "run_id")
            .unwrap();
        assert_eq!(run_id.get::<i64, _>("notnull"), 1);
        assert_eq!(run_id.get::<Option<String>, _>("dflt_value"), None);

        let message_json = serde_json::to_string(&Message::user("missing run")).unwrap();
        let result = sqlx::query(
            "INSERT INTO messages (ts, epoch, message_json, message_type) VALUES (?, 0, ?, 'user')",
        )
        .bind(Utc::now().to_rfc3339())
        .bind(message_json)
        .execute(&pool)
        .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn legacy_schema_migrates_existing_rows_to_the_reserved_run_id() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&tmp.path().join("legacy.sqlite"))
            .await
            .unwrap();
        sqlx::query(
            r#"
            CREATE TABLE messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts TEXT NOT NULL,
                epoch INTEGER NOT NULL DEFAULT 0,
                message_json TEXT NOT NULL,
                message_type TEXT NOT NULL,
                user_content_type TEXT,
                assistant_content_type TEXT,
                synthetic_by TEXT,
                is_final_response INTEGER,
                ext_data TEXT
            )
            "#,
        )
        .execute(&pool)
        .await
        .unwrap();
        let message_json = serde_json::to_string(&Message::user("legacy")).unwrap();
        sqlx::query(
            "INSERT INTO messages (id, ts, epoch, message_json, message_type) VALUES (7, ?, 2, ?, 'user')",
        )
        .bind(Utc::now().to_rfc3339())
        .bind(message_json)
        .execute(&pool)
        .await
        .unwrap();

        ConversationData::create_schema(&pool).await.unwrap();

        let migrated: (i64, String) = sqlx::query_as("SELECT id, run_id FROM messages")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(migrated.0, 7);
        assert_eq!(migrated.1, crate::run_id::LEGACY_UNASSIGNED_RUN_ID);
    }

    #[tokio::test]
    async fn runtime_persistence_rejects_the_reserved_legacy_run_id() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let record = ConversationData::from_message(
            Utc::now(),
            0,
            crate::run_id::LEGACY_UNASSIGNED_RUN_ID,
            Message::user("live"),
            None,
            false,
            None,
        );
        assert!(record.upsert(&pool).await.is_err());
    }

    #[tokio::test]
    async fn plain_text_round_trips_without_touching_media_table() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;

        let record = ConversationData::from_message(
            Utc::now(),
            0,
            "test-run",
            Message::user("hi"),
            None,
            false,
            None,
        );
        let id = record.upsert(&pool).await.unwrap();

        let loaded = ConversationData::find_by_id(&pool, &id).await.unwrap();
        let Message::User { content } = &loaded.message else {
            panic!("expected a user message, got {:?}", loaded.message);
        };
        let Some(UserContent::Text(text)) = content.first() else {
            panic!("expected text content, got {content:?}");
        };
        assert_eq!(text.text, "hi");

        let media_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM message_media")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(media_count, 0);
    }

    #[tokio::test]
    async fn replayable_assistant_and_tool_history_round_trip_exactly() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let assistant = crate::model::tools::history_fixture();
        let call = ToolCall::from_wire(
            "call_123",
            ToolFunction::new(
                rig_core::message::ToolName::new("lookup").unwrap(),
                json!({"q":"rig"}),
            ),
        );
        let tool_result = Message::User {
            content: vec![UserContent::ToolResult(
                call.result(vec![ToolResultContent::text("result")]),
            )],
        };

        for message in [assistant, tool_result] {
            let record = ConversationData::from_message(
                Utc::now(),
                0,
                "test-run",
                message.clone(),
                None,
                false,
                None,
            );
            let id = record.upsert(&pool).await.unwrap();
            let loaded = ConversationData::find_by_id(&pool, &id).await.unwrap();
            assert_eq!(loaded.message, message);
        }
    }

    #[test]
    fn rig_041_persisted_tool_history_migrates_to_the_current_schema() {
        let mut assistant_value = json!({
            "role": "assistant",
            "id": "msg_123",
            "content": [
                {
                    "text": "Hello",
                    "citations": [{"type": "char_location", "start_char_index": 0}]
                },
                {
                    "id": "fc_123",
                    "call_id": "call_123",
                    "function": {"name": "lookup", "arguments": {"q": "rig"}},
                    "signature": null
                }
            ]
        });
        migrate_rig_041_message_value(&mut assistant_value);
        let assistant: Message = serde_json::from_value(assistant_value).unwrap();
        let Message::Assistant(rig_core::message::AssistantMessage { content, .. }) = assistant
        else {
            panic!("expected assistant message");
        };
        let AssistantContent::Text(text) = &content[0] else {
            panic!("expected assistant text");
        };
        assert!(
            text.native
                .as_ref()
                .and_then(|native| native.item.get("citations"))
                .is_some()
        );
        let AssistantContent::ToolCall(call) = &content[1] else {
            panic!("expected tool call");
        };
        assert_eq!(call.id.wire().as_ref(), "call_123");
        assert_eq!(call.id.wire().as_ref(), "call_123");
        assert_eq!(
            call.native
                .as_ref()
                .and_then(|native| native.item.get("id"))
                .and_then(Value::as_str),
            Some("fc_123")
        );

        let mut result_value = json!({
            "role": "user",
            "content": [{
                "type": "toolresult",
                "id": "fc_123",
                "call_id": "call_123",
                "content": [{"type": "text", "text": "result"}]
            }]
        });
        migrate_rig_041_message_value(&mut result_value);
        let result: Message = serde_json::from_value(result_value).unwrap();
        let Message::User { content } = result else {
            panic!("expected user message");
        };
        let UserContent::ToolResult(result) = &content[0] else {
            panic!("expected tool result");
        };
        assert_eq!(result.call.wire().as_ref(), "call_123");
        assert_eq!(result.call.wire().as_ref(), "call_123");
        assert_eq!(result.name.as_str(), "legacy_unknown_tool");
    }

    #[tokio::test]
    async fn inline_media_is_externalized_and_restored() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;

        let raw_bytes = b"not-a-real-png-but-good-enough".to_vec();
        let encoded = base64::engine::general_purpose::STANDARD.encode(&raw_bytes);
        let message = image_message(&encoded);

        let record = ConversationData::from_message(
            Utc::now(),
            0,
            "test-run",
            message.clone(),
            None,
            false,
            None,
        );
        let id = record.upsert(&pool).await.unwrap();

        // The stored JSON blob must not contain the raw base64 payload —
        // that's the whole point of externalizing it.
        let stored_json: String =
            sqlx::query_scalar("SELECT message_json FROM messages WHERE id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(!stored_json.contains(&encoded));
        assert!(stored_json.contains("media_ref"));

        let media_rows: Vec<(i64, Option<i64>, Vec<u8>)> =
            sqlx::query_as("SELECT id, conversation_id, data FROM message_media")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(media_rows.len(), 1);
        assert_eq!(media_rows[0].1, Some(id));
        assert_eq!(media_rows[0].2, raw_bytes);

        let loaded = ConversationData::find_by_id(&pool, &id).await.unwrap();
        assert_eq!(loaded.message, message);
        assert_eq!(image_base64(&loaded.message), encoded);
    }

    #[tokio::test]
    async fn upserting_an_existing_row_only_patches_mutable_fields() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;

        let encoded = base64::engine::general_purpose::STANDARD.encode(b"original-bytes");
        let record = ConversationData::from_message(
            Utc::now(),
            0,
            "test-run",
            image_message(&encoded),
            None,
            false,
            None,
        );
        let id = record.upsert(&pool).await.unwrap();

        let mut loaded = ConversationData::find_by_id(&pool, &id).await.unwrap();
        assert!(!loaded.is_final_response);

        // Swap in different content and flip the mutable flags, then
        // upsert again — this simulates a caller that re-upserts an
        // already-persisted record.
        loaded.message =
            image_message(&base64::engine::general_purpose::STANDARD.encode(b"different-bytes"));
        loaded.is_final_response = true;
        loaded.ext_data = Some(json!({ "note": "done" }));
        let same_id = loaded.upsert(&pool).await.unwrap();
        assert_eq!(same_id, id);

        // The mutable fields changed...
        let reloaded = ConversationData::find_by_id(&pool, &id).await.unwrap();
        assert!(reloaded.is_final_response);
        assert_eq!(reloaded.ext_data, Some(json!({ "note": "done" })));
        // ...but the message content did not, and no second media row was
        // created for it.
        assert_eq!(image_base64(&reloaded.message), encoded);
        let media_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM message_media")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(media_count, 1);
    }

    #[tokio::test]
    async fn upserting_a_nonexistent_id_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;

        let mut record = ConversationData::from_message(
            Utc::now(),
            0,
            "test-run",
            Message::user("hi"),
            None,
            false,
            None,
        );
        record.id = 999;
        assert!(record.upsert(&pool).await.is_err());
    }

    #[tokio::test]
    async fn deleting_a_conversation_row_cleans_up_its_media() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;

        let encoded = base64::engine::general_purpose::STANDARD.encode(b"bytes");
        let record = ConversationData::from_message(
            Utc::now(),
            0,
            "test-run",
            image_message(&encoded),
            None,
            false,
            None,
        );
        let id = record.upsert(&pool).await.unwrap();

        let loaded = ConversationData::find_by_id(&pool, &id).await.unwrap();
        loaded.delete(&pool).await.unwrap();

        let media_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM message_media")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(media_count, 0);
    }

    #[tokio::test]
    async fn batch_read_hydrates_media_in_one_shared_lookup() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;

        let mut expected = Vec::new();
        for i in 0..3u8 {
            let bytes = vec![i; 4];
            let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
            let message = image_message(&encoded);
            ConversationData::from_message(Utc::now(), 0, "test-run", message, None, false, None)
                .upsert(&pool)
                .await
                .unwrap();
            expected.push(encoded);
        }

        let loaded = ConversationData::get_epoch(&pool, Some(0)).await.unwrap();
        assert_eq!(loaded.len(), expected.len());
        for (got, want) in loaded.iter().zip(expected.iter()) {
            assert_eq!(&image_base64(&got.message), want);
        }
    }
}
