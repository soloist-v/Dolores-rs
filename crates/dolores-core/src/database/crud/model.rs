use crate::database::model::{ModelData, ProviderData};
use sqlx::{Row, SqlitePool};

// 主要实现CRUD (upsert 已合并进 database::model 的 Table::upsert 实现)
impl ProviderData {
    pub async fn all(pool: &SqlitePool) -> sqlx::Result<Vec<ProviderData>> {
        let rows = sqlx::query(
            "SELECT id, name, icon_data, icon_media_type, base_url, key, api_protocol FROM providers ORDER BY id",
        )
        .fetch_all(pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| ProviderData {
                id: row.get("id"),
                name: row.try_get("name").unwrap_or_default(),
                icon_data: row.try_get("icon_data").unwrap_or_default(),
                icon_media_type: row.try_get("icon_media_type").unwrap_or_default(),
                base_url: row.try_get("base_url").unwrap_or_default(),
                key: row.try_get("key").unwrap_or_default(),
                api_protocol: row
                    .try_get::<String, _>("api_protocol")
                    .unwrap_or_default()
                    .parse()
                    .unwrap_or_default(),
            })
            .collect())
    }

    /// Returns every model belonging to this provider.
    pub async fn models(&self, pool: &SqlitePool) -> sqlx::Result<Vec<ModelData>> {
        let rows = sqlx::query(
            r#"
            SELECT id, provider_id, name, api_model, api_protocol, modalities_json,
                   is_default, max_retries, max_context_tokens, max_completion_tokens,
                   max_parallel_tool_calls, temperature, additional_params_schema_json,
                   default_additional_params_json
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
    /// Returns the model marked as the global default.
    pub async fn default_model(pool: &SqlitePool) -> sqlx::Result<Option<ModelData>> {
        let row = sqlx::query(
            r#"
            SELECT id, provider_id, name, api_model, api_protocol, modalities_json,
                   is_default, max_retries, max_context_tokens, max_completion_tokens,
                   max_parallel_tool_calls, temperature, additional_params_schema_json,
                   default_additional_params_json
            FROM models
            WHERE is_default = 1
            ORDER BY id ASC
            LIMIT 1
            "#,
        )
        .fetch_optional(pool)
        .await?;
        Ok(row.map(crate::database::model::row_to_model))
    }

    /// Atomically marks `model_id` as the global default and clears every
    /// other model. Returns `RowNotFound` if the target does not exist.
    pub async fn mark_default(pool: &SqlitePool, model_id: &str) -> sqlx::Result<()> {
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

        sqlx::query("UPDATE models SET is_default = 0 WHERE id != ?")
            .bind(model_id)
            .execute(&mut *tx)
            .await?;

        sqlx::query("UPDATE models SET is_default = 1 WHERE id = ?")
            .bind(model_id)
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;
        Ok(())
    }

    pub async fn get_provider(&self, pool: &SqlitePool) -> sqlx::Result<ProviderData> {
        let row = sqlx::query(
            "SELECT id, name, icon_data, icon_media_type, base_url, key, api_protocol FROM providers WHERE id = ?",
        )
            .bind(&self.provider_id)
            .fetch_one(pool)
            .await?;
        Ok(ProviderData {
            id: row.try_get("id").unwrap_or_default(),
            name: row.try_get("name").unwrap_or_default(),
            icon_data: row.try_get("icon_data").unwrap_or_default(),
            icon_media_type: row.try_get("icon_media_type").unwrap_or_default(),
            base_url: row.try_get("base_url").unwrap_or_default(),
            key: row.try_get("key").unwrap_or_default(),
            api_protocol: row
                .try_get::<String, _>("api_protocol")
                .unwrap_or_default()
                .parse()
                .unwrap_or_default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::crud::open_sqlite_pool;
    use crate::database::model::Table;
    use crate::model::ModelCapabilities;

    fn model(id: &str, is_default: bool) -> ModelData {
        ModelData {
            id: id.to_string(),
            provider_id: "provider-1".to_string(),
            name: id.to_string(),
            api_model: id.to_string(),
            api_protocol: crate::model::ApiProtocol::OpenAiResponses,
            capabilities: ModelCapabilities::default(),
            is_default,
            max_retries: 3,
            max_context_tokens: None,
            max_completion_tokens: None,
            max_parallel_tool_calls: 1,
            temperature: 0.7,
            additional_params_schema: serde_json::json!({}),
            default_additional_params: serde_json::json!({}),
        }
    }

    #[tokio::test]
    async fn mark_default_keeps_only_one_global_default() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&tmp.path().join("data.sqlite"))
            .await
            .unwrap();
        ProviderData::create_schema(&pool).await.unwrap();
        ModelData::create_schema(&pool).await.unwrap();
        ProviderData {
            id: "provider-1".to_string(),
            name: "provider".to_string(),
            icon_data: Vec::new(),
            icon_media_type: String::new(),
            base_url: String::new(),
            key: String::new(),
            api_protocol: crate::model::ApiProtocol::OpenAiResponses,
        }
        .upsert(&pool)
        .await
        .unwrap();
        model("first", true).upsert(&pool).await.unwrap();
        model("second", false).upsert(&pool).await.unwrap();

        ModelData::mark_default(&pool, "second").await.unwrap();

        let default = ModelData::default_model(&pool).await.unwrap().unwrap();
        assert_eq!(default.id, "second");
        assert_eq!(
            default.api_protocol,
            crate::model::ApiProtocol::OpenAiResponses
        );
        let provider = ProviderData::find_by_id(&pool, "provider-1").await.unwrap();
        assert!(
            provider
                .models(&pool)
                .await
                .unwrap()
                .iter()
                .all(|model| { model.api_protocol == crate::model::ApiProtocol::OpenAiResponses })
        );
        assert!(
            !ModelData::find_by_id(&pool, "first")
                .await
                .unwrap()
                .is_default
        );
    }
}
