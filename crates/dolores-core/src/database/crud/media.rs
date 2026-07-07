use crate::database::model::ConversationMediaData;
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};
use std::collections::HashMap;

impl ConversationMediaData {
    /// Batch-fetches `{id: data}` for every id in `ids` in a single query,
    /// so callers hydrating many `messages` rows at once (see
    /// `database::model::conversation::rows_to_conversation_data`) don't pay
    /// one round trip per referenced media blob.
    pub async fn find_by_ids(
        pool: &SqlitePool,
        ids: &[i64],
    ) -> anyhow::Result<HashMap<i64, Vec<u8>>> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let mut builder: QueryBuilder<Sqlite> =
            QueryBuilder::new("SELECT id, data FROM message_media WHERE id IN (");
        let mut separated = builder.separated(", ");
        for id in ids {
            separated.push_bind(*id);
        }
        separated.push_unseparated(")");
        let rows = builder.build().fetch_all(pool).await?;
        let mut out = HashMap::with_capacity(rows.len());
        for row in rows {
            let id: i64 = row.try_get("id")?;
            let data: Vec<u8> = row.try_get("data")?;
            out.insert(id, data);
        }
        Ok(out)
    }

    /// Backfills `conversation_id` on freshly-inserted media rows once the
    /// owning `messages` row id is known (media rows are written *before*
    /// the message row so `message_json` can embed their ids — see
    /// `ConversationData::upsert`).
    pub async fn set_conversation_id(
        pool: &SqlitePool,
        ids: &[i64],
        conversation_id: i64,
    ) -> anyhow::Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let mut builder: QueryBuilder<Sqlite> =
            QueryBuilder::new("UPDATE message_media SET conversation_id = ");
        builder.push_bind(conversation_id);
        builder.push(" WHERE id IN (");
        let mut separated = builder.separated(", ");
        for id in ids {
            separated.push_bind(*id);
        }
        separated.push_unseparated(")");
        builder.build().execute(pool).await?;
        Ok(())
    }

    /// Deletes every media row owned by `conversation_id`. There's no
    /// `FOREIGN KEY ... ON DELETE CASCADE` for this (SQLite FK enforcement
    /// isn't enabled on this connection), so `ConversationData::delete`
    /// calls this explicitly to avoid leaking orphaned blobs.
    pub async fn delete_by_conversation_id(
        pool: &SqlitePool,
        conversation_id: i64,
    ) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM message_media WHERE conversation_id = ?")
            .bind(conversation_id)
            .execute(pool)
            .await?;
        Ok(())
    }
}
