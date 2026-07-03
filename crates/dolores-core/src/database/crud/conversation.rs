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
}