use crate::database::model::{DefaultModelIdx, ModelData, ProviderData};
use bitvec::view::BitView;
use sqlx::{Row, SqlitePool};

// 主要实现CRUD (upsert 已合并进 database::model 的 Table::upsert 实现)
impl ProviderData {
    pub async fn all(pool: &SqlitePool) -> sqlx::Result<Vec<ProviderData>> {
        let rows = sqlx::query("SELECT id, name, base_url, key FROM providers ORDER BY id")
            .fetch_all(pool)
            .await?;
        Ok(rows
            .into_iter()
            .map(|row| ProviderData {
                id: row.get("id"),
                name: row.try_get("name").unwrap_or_default(),
                base_url: row.try_get("base_url").unwrap_or_default(),
                key: row.try_get("key").unwrap_or_default(),
            })
            .collect())
    }

    /// Returns every model belonging to this provider.
    pub async fn models(&self, pool: &SqlitePool) -> sqlx::Result<Vec<ModelData>> {
        let rows = sqlx::query(
            r#"
            SELECT id, provider_id, name, api_model, modalities_json,
                   is_default, max_retries, max_context_tokens, max_completion_tokens,
                   max_parallel_tool_calls, temperature
            FROM models
            WHERE provider_id = ?
            ORDER BY id
            "#,
        )
        .bind(&self.id)
        .fetch_all(pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(crate::database::model::row_to_model)
            .collect())
    }
}
// 主要实现CRUD (upsert 已合并进 database::model 的 Table::upsert 实现)
impl ModelData {
    /// Return the model flagged as default for `idx`. The default flag is
    /// stored as a bitmask (`is_default`) so a single row can be marked
    /// default for any subset of {Main, Sub, Recovery}; we filter on the
    /// relevant bit here.
    ///
    /// The mask is built through the same `Lsb0` `BitView` that
    /// `ModelData::is_default`/`set_default` use, so the SQL bit index
    /// is guaranteed to stay aligned with the Rust enum's `#[repr(usize)]
    /// as_index` — adding a new `DefaultModelIdx` variant only requires
    /// keeping the bit order in sync here and on the model side.
    ///
    /// When multiple rows claim the same default slot we return the
    /// first by `id` to keep the answer stable; callers should treat
    /// duplicates as a config error.
    pub async fn default_model(
        pool: &SqlitePool,
        idx: DefaultModelIdx,
    ) -> sqlx::Result<Option<ModelData>> {
        let mut mask_bits = 0u32;
        mask_bits
            .view_bits_mut::<bitvec::prelude::Lsb0>()
            .set(idx as usize, true);
        let mask = mask_bits;
        let row = sqlx::query(
            r#"
            SELECT id, provider_id, name, api_model, modalities_json,
                   is_default, max_retries, max_context_tokens, max_completion_tokens,
                   max_parallel_tool_calls, temperature
            FROM models
            WHERE (is_default & ?) != 0
            ORDER BY id ASC
            LIMIT 1
            "#,
        )
        .bind(mask as i64)
        .fetch_optional(pool)
        .await?;
        Ok(row.map(crate::database::model::row_to_model))
    }

    /// Atomically sets the `idx` bit in `is_default` for `model_id` and
    /// clears the same bit on every other row. This keeps
    /// `default_model(idx)` deterministic (it returns the row that was last
    /// set, not the one with the lowest `id`). Runs inside a SQLite
    /// transaction so the two UPDATE statements are never partially visible.
    ///
    /// Returns `Err` if `model_id` does not exist.
    pub async fn mark_default(
        pool: &SqlitePool,
        model_id: &str,
        idx: DefaultModelIdx,
    ) -> sqlx::Result<()> {
        let mut mask_bits = 0u32;
        mask_bits
            .view_bits_mut::<bitvec::prelude::Lsb0>()
            .set(idx as usize, true);
        let mask = mask_bits as i64;

        let mut tx = pool.begin().await?;

        // 1. Verify the target row exists; otherwise the idempotent "clear all"
        //    step below would silently do nothing.
        let exists = sqlx::query_scalar::<_, i64>("SELECT 1 FROM models WHERE id = ?")
            .bind(model_id)
            .fetch_optional(&mut *tx)
            .await?
            .is_some();
        if !exists {
            // Clean rollback is cheap; we could also propagate via `?` but
            // `NotFound` is more specific for callers that want to distinguish
            // "model not found" from "DB error".
            sqlx::query("ROLLBACK").execute(&mut *tx).await?;
            return Err(sqlx::Error::RowNotFound);
        }

        // 2. Clear the bit on every other row so only one row holds it.
        sqlx::query("UPDATE models SET is_default = is_default & ~? WHERE id != ?")
            .bind(mask)
            .bind(model_id)
            .execute(&mut *tx)
            .await?;

        // 3. Set the bit on the target row.
        sqlx::query("UPDATE models SET is_default = is_default | ? WHERE id = ?")
            .bind(mask)
            .bind(model_id)
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;
        Ok(())
    }

    pub async fn get_provider(&self, pool: &SqlitePool) -> sqlx::Result<ProviderData> {
        let row = sqlx::query("SELECT id, name, base_url, key FROM providers WHERE id = ?")
            .bind(&self.provider_id)
            .fetch_one(pool)
            .await?;
        Ok(ProviderData {
            id: row.try_get("id").unwrap_or_default(),
            name: row.try_get("name").unwrap_or_default(),
            base_url: row.try_get("base_url").unwrap_or_default(),
            key: row.try_get("key").unwrap_or_default(),
        })
    }
}
