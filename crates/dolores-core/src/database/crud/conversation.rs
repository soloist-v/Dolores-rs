// 主要实现CRUD (insert/upsert 已合并进 database::model 的 Table::upsert 实现)

use crate::database::model::{row_to_conversation_data, ConversationData};
use sqlx::SqlitePool;

impl ConversationData {
    /// Returns all messages for `epoch`, ordered oldest-first. When `epoch`
    /// is `None`, resolves to the latest (highest) epoch recorded in the
    /// table, which is what context recovery should restore from.
    pub async fn get_epoch(pool: &SqlitePool, epoch: Option<usize>) -> anyhow::Result<Vec<Self>> {
        let epoch = match epoch {
            Some(epoch) => epoch,
            None => {
                let latest: Option<i64> = sqlx::query_scalar("SELECT MAX(epoch) FROM messages")
                    .fetch_one(pool)
                    .await?;
                let Some(latest) = latest else {
                    return Ok(Vec::new());
                };
                latest.max(0) as usize
            }
        };
        let rows = sqlx::query(
            r#"
            SELECT id, ts, epoch, message_json, message_type, user_content_type, assistant_content_type
            FROM messages
            WHERE epoch = ?
            ORDER BY id ASC
            "#,
        )
        .bind(epoch as i64)
        .fetch_all(pool)
        .await?;
        rows.into_iter().map(row_to_conversation_data).collect()
    }

    /// Return the most recent `num` user messages, oldest-first.
    ///
    /// "Recent" is defined by `id` (which is `AUTOINCREMENT` for
    /// `messages`, so it matches insertion order); we order descending
    /// in SQL and then reverse so the caller receives the natural
    /// oldest-first ordering.
    ///
    /// Synthetic user messages — those produced by the agent's tool
    /// pipeline rather than typed by a real user — are excluded
    /// (`synthetic_by IS NULL`). Recovery context wants anchors from
    /// the actual human, so e.g. tool-result reminders and tool
    /// continuations shouldn't count toward the "last 3 inputs" window.
    pub async fn recent_user_inputs(
        pool: &SqlitePool,
        num: usize,
    ) -> anyhow::Result<Vec<Self>> {
        let rows = sqlx::query(
            r#"
            SELECT id, ts, epoch, message_json, message_type, user_content_type,
                   assistant_content_type, synthetic_by, is_final_response
            FROM messages
            WHERE message_type = 'user' AND synthetic_by IS NULL
            ORDER BY id DESC
            LIMIT ?
            "#,
        )
        .bind(num as i64)
        .fetch_all(pool)
        .await?;
        let mut out: Vec<Self> = rows
            .into_iter()
            .map(row_to_conversation_data)
            .collect::<anyhow::Result<Vec<_>>>()?;
        out.reverse();
        Ok(out)
    }
    /// Return `(recent_assistant_messages, final_answer)` where the
    /// first element is the most recent `num` assistant messages in
    /// oldest-first order, and the second is the most recent assistant
    /// message flagged as the final response for the task, if any.
    ///
    /// A "final answer" is an assistant message with
    /// `is_final_response = 1`; we look it up independently because
    /// recovery context wants the final answer even if it falls
    /// outside the recent `num`-message window.
    pub async fn recent_assistant_sections(
        pool: &SqlitePool,
        num: usize,
    ) -> anyhow::Result<(Vec<Self>, Option<Self>)> {
        let rows = sqlx::query(
            r#"
            SELECT id, ts, epoch, message_json, message_type, user_content_type,
                   assistant_content_type, synthetic_by, is_final_response
            FROM messages
            WHERE message_type = 'assistant'
            ORDER BY id DESC
            LIMIT ?
            "#,
        )
        .bind(num as i64)
        .fetch_all(pool)
        .await?;
        let mut recent: Vec<Self> = rows
            .into_iter()
            .map(row_to_conversation_data)
            .collect::<anyhow::Result<Vec<_>>>()?;
        recent.reverse();
        let final_row = sqlx::query(
            r#"
            SELECT id, ts, epoch, message_json, message_type, user_content_type,
                   assistant_content_type, synthetic_by, is_final_response
            FROM messages
            WHERE message_type = 'assistant' AND is_final_response = 1
            ORDER BY id DESC
            LIMIT 1
            "#,
        )
        .fetch_optional(pool)
        .await?;
        let final_answer = final_row.map(row_to_conversation_data).transpose()?;
        Ok((recent, final_answer))
    }
}
