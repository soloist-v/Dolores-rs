use crate::database::model::{DefaultModelIdx, ModelData, ProviderData};
use bitvec::view::BitView;
use sqlx::{Row, SqlitePool};

// 主要实现CRUD (upsert 已合并进 database::model 的 Table::upsert 实现)
impl ProviderData {
    pub async fn all() -> sqlx::Result<Vec<ProviderData>> {
        todo!()
    }

    pub async fn models(&self) -> sqlx::Result<Vec<ModelData>> {
        todo!()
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
