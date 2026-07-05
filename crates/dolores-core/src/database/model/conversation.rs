use chrono::{DateTime, Utc};
use rig_core::completion::{AssistantContent, Message};
use rig_core::message::{Text, UserContent};
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqlitePool};
use std::str::FromStr;
use strum::{AsRefStr, EnumString};

use crate::database::model::Table;

type ContextEpoch = usize;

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
    message_json TEXT NOT NULL,
    message_type TEXT NOT NULL,
    user_content_type TEXT,
    assistant_content_type TEXT,
    synthetic_by TEXT,
    is_final_response INTEGER
);
"#;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ConversationData {
    pub id: usize,
    pub ts: DateTime<Utc>,
    // 一个Agent的Context可能有很多纪元，都是这个Agent的历史，所以需要用epoch区分
    // 恢复Context的时候需要查找最新的epoch进行恢复
    pub epoch: ContextEpoch,
    pub message: Message,
    pub message_type: MessageType,
    pub user_content_type: Option<UserContentType>,
    pub assistant_content_type: Option<AssistantContentType>,
    pub synthetic_by: Option<String>,
    pub is_final_response: bool,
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
    pub fn from_message(
        ts: DateTime<Utc>,
        epoch: ContextEpoch,
        message: Message,
        synthetic_by: Option<String>,
        is_final_response: bool,
    ) -> Self {
        let (message_type, user_content_type, assistant_content_type) = classify_message(&message);
        Self {
            id: 0,
            ts,
            epoch,
            message,
            message_type,
            user_content_type,
            assistant_content_type,
            synthetic_by,
            is_final_response,
        }
    }
}

impl Table for ConversationData {
    type PrimaryKey = usize;

    fn table_name() -> &'static str {
        MESSAGES_TABLE_NAME
    }

    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query(MESSAGES_SCHEMA_SQL).execute(pool).await?;
        Ok(())
    }

    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
        let message_json = serde_json::to_string(&self.message)?;
        // Bind NULL (not a literal 0) when there's no id yet, so SQLite's
        // AUTOINCREMENT assigns a fresh one; a freshly assigned id can never
        // collide, so ON CONFLICT only ever fires for a genuine update.
        let id_param = if self.id == 0 {
            None
        } else {
            Some(self.id as i64)
        };
        let id: i64 = sqlx::query_scalar(
            r#"
            INSERT INTO messages (id, ts, epoch, message_json, message_type, user_content_type, assistant_content_type)
            VALUES (?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                ts = excluded.ts,
                epoch = excluded.epoch,
                message_json = excluded.message_json,
                message_type = excluded.message_type,
                user_content_type = excluded.user_content_type,
                assistant_content_type = excluded.assistant_content_type,
                synthetic_by = excluded.synthetic_by,
                is_final_response = excluded.is_final_response
            RETURNING id
            "#,
        )
        .bind(id_param)
        .bind(self.ts.to_rfc3339())
        .bind(self.epoch as i64)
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
        .fetch_one(pool)
        .await?;
        Ok(id.max(0) as usize)
    }

    async fn find_by_id(pool: &SqlitePool, id: Self::PrimaryKey) -> anyhow::Result<Self> {
        let row = sqlx::query(
            r#"
            SELECT id, ts, epoch, message_json, message_type, user_content_type, assistant_content_type, synthetic_by, is_final_response
            FROM messages
            WHERE id = ?
            "#,
        )
        .bind(id as i64)
        .fetch_one(pool)
        .await?;
        row_to_conversation_data(row)
    }

    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        if self.id == 0 {
            anyhow::bail!("conversation record id must be set to delete");
        }
        sqlx::query("DELETE FROM messages WHERE id = ?")
            .bind(self.id as i64)
            .execute(pool)
            .await?;
        Ok(())
    }
}

// pub(crate) so `database::crud::conversation` can build `ConversationData`
// values from ad-hoc queries (e.g. filtering by epoch) without duplicating
// the row-mapping logic.
pub(crate) fn row_to_conversation_data(
    row: sqlx::sqlite::SqliteRow,
) -> anyhow::Result<ConversationData> {
    let message_json: String = row.get("message_json");
    let message: Message =
        serde_json::from_str(&message_json).map_err(|err| anyhow::anyhow!("{err}"))?;
    Ok(ConversationData {
        id: row.try_get::<i64, _>("id").unwrap_or(0).max(0) as usize,
        ts: row
            .get::<String, _>("ts")
            .parse()
            .unwrap_or_else(|_| Utc::now()),
        epoch: row.try_get::<i64, _>("epoch").unwrap_or(0).max(0) as usize,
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
    })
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
        Message::Assistant { content, .. } => {
            let assistant_type = content.iter().find_map(|item| match item {
                AssistantContent::Text(Text { .. }) => Some(AssistantContentType::Text),
                AssistantContent::ToolCall(_) => Some(AssistantContentType::ToolCall),
                AssistantContent::Reasoning(_) => Some(AssistantContentType::Reasoning),
                AssistantContent::Image(_) => Some(AssistantContentType::Image),
            });
            (
                MessageType::Assistant,
                None,
                assistant_type.or(Some(AssistantContentType::Text)),
            )
        }
    }
}
