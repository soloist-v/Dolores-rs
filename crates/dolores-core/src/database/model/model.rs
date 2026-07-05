use crate::database::model::Table;
use crate::model::{ModelCapabilities, ModelModalities};
use bitvec::view::BitView;
use sqlx::{Row, SqlitePool};

#[derive(Debug, Clone)]
pub struct ProviderData {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub key: String,
}

#[derive(Debug, Copy, Clone)]
#[repr(usize)]
pub enum DefaultModelIdx {
    Main,
    Sub,
    Recovery,
}
#[derive(Debug, Clone)]
pub struct ModelData {
    pub id: String,
    pub provider_id: String,
    pub name: String,
    pub api_model: String,
    pub capabilities: ModelCapabilities,
    pub is_default: u32,
    pub max_retries: usize,
    pub max_context_tokens: Option<usize>,
    pub max_completion_tokens: Option<usize>,
    pub max_parallel_tool_calls: usize,
}

impl ModelData {
    pub fn is_default(&self, idx: DefaultModelIdx) -> bool {
        let bits = self.is_default.view_bits::<bitvec::prelude::Lsb0>();
        bits[idx as usize]
    }

    pub fn set_default(&mut self, idx: DefaultModelIdx, val: bool) {
        let bits = self.is_default.view_bits_mut::<bitvec::prelude::Lsb0>();
        bits.set(idx as usize, val);
    }
}

impl Table for ProviderData {
    type PrimaryKey = String;

    fn table_name() -> &'static str {
        "providers"
    }

    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS providers (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL DEFAULT '',
                base_url TEXT NOT NULL DEFAULT '',
                key TEXT NOT NULL DEFAULT ''
            );
            "#,
        )
        .execute(pool)
        .await?;
        Ok(())
    }

    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
        sqlx::query(
            r#"
            INSERT INTO providers (id, name, base_url, key)
            VALUES (?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                base_url = excluded.base_url,
                key = excluded.key
            "#,
        )
        .bind(&self.id)
        .bind(&self.name)
        .bind(&self.base_url)
        .bind(&self.key)
        .execute(pool)
        .await?;
        Ok(self.id.clone())
    }

    async fn find_by_id(pool: &SqlitePool, id: Self::PrimaryKey) -> anyhow::Result<Self> {
        let row = sqlx::query("SELECT id, name, base_url, key FROM providers WHERE id = ?")
            .bind(id)
            .fetch_one(pool)
            .await?;
        Ok(ProviderData {
            id: row.get("id"),
            name: row.try_get("name").unwrap_or_default(),
            base_url: row.try_get("base_url").unwrap_or_default(),
            key: row.try_get("key").unwrap_or_default(),
        })
    }

    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM providers WHERE id = ?")
            .bind(&self.id)
            .execute(pool)
            .await?;
        Ok(())
    }
}

impl Table for ModelData {
    type PrimaryKey = String;

    fn table_name() -> &'static str {
        "models"
    }

    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS models (
                id TEXT PRIMARY KEY,
                provider_id TEXT NOT NULL,
                name TEXT NOT NULL DEFAULT '',
                api_model TEXT NOT NULL DEFAULT '',
                modalities_json TEXT NOT NULL DEFAULT '',
                is_default INTEGER NOT NULL DEFAULT 0,
                max_retries INTEGER NOT NULL DEFAULT 0,
                max_context_tokens INTEGER NOT NULL DEFAULT 0,
                max_completion_tokens INTEGER NOT NULL DEFAULT 0,
                max_parallel_tool_calls INTEGER NOT NULL DEFAULT 1,
                FOREIGN KEY(provider_id) REFERENCES providers(id) ON DELETE CASCADE
            );
            "#,
        )
        .execute(pool)
        .await?;
        Ok(())
    }

    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
        sqlx::query(
            r#"
            INSERT INTO models
                (id, provider_id, name, api_model, modalities_json, is_default, max_retries,
                 max_context_tokens, max_completion_tokens, max_parallel_tool_calls)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                provider_id = excluded.provider_id,
                name = excluded.name,
                api_model = excluded.api_model,
                modalities_json = excluded.modalities_json,
                is_default = excluded.is_default,
                max_retries = excluded.max_retries,
                max_context_tokens = excluded.max_context_tokens,
                max_completion_tokens = excluded.max_completion_tokens,
                max_parallel_tool_calls = excluded.max_parallel_tool_calls
            "#,
        )
        .bind(&self.id)
        .bind(&self.provider_id)
        .bind(&self.name)
        .bind(&self.api_model)
        .bind(model_capabilities_json(&self.capabilities))
        .bind(self.is_default)
        .bind(self.max_retries as i64)
        .bind(optional_token_limit_to_db(self.max_context_tokens))
        .bind(optional_token_limit_to_db(self.max_completion_tokens))
        .bind(self.max_parallel_tool_calls as i64)
        .execute(pool)
        .await?;
        Ok(self.id.clone())
    }

    async fn find_by_id(pool: &SqlitePool, id: Self::PrimaryKey) -> anyhow::Result<Self> {
        let row = sqlx::query(
            r#"
            SELECT id, provider_id, name, api_model, modalities_json,
                   is_default, max_retries, max_context_tokens, max_completion_tokens,
                   max_parallel_tool_calls
            FROM models
            WHERE id = ?
            "#,
        )
        .bind(id)
        .fetch_one(pool)
        .await?;
        Ok(row_to_model(row))
    }

    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM models WHERE id = ?")
            .bind(&self.id)
            .execute(pool)
            .await?;
        Ok(())
    }
}

pub(crate) fn row_to_model(row: sqlx::sqlite::SqliteRow) -> ModelData {
    ModelData {
        id: row.get("id"),
        provider_id: row.get("provider_id"),
        name: row.get("name"),
        api_model: row.get("api_model"),
        capabilities: model_capabilities_from_row(&row),
        is_default: row.try_get::<u32, _>("is_default").unwrap_or(0),
        max_retries: row.try_get::<i64, _>("max_retries").unwrap_or(0).max(0) as usize,
        max_context_tokens: optional_token_limit_from_row(&row, "max_context_tokens"),
        max_completion_tokens: optional_token_limit_from_row(&row, "max_completion_tokens"),
        max_parallel_tool_calls: row
            .try_get::<i64, _>("max_parallel_tool_calls")
            .unwrap_or(1)
            .max(64) as usize,
    }
}

fn optional_token_limit_to_db(value: Option<usize>) -> i64 {
    value
        .and_then(|value| i64::try_from(value).ok())
        .unwrap_or(0)
}

fn optional_token_limit_from_row(row: &sqlx::sqlite::SqliteRow, column: &str) -> Option<usize> {
    row.try_get::<i64, _>(column)
        .ok()
        .and_then(|value| usize::try_from(value).ok())
        .filter(|value| *value > 0)
}

fn model_capabilities_json(capabilities: &ModelCapabilities) -> String {
    serde_json::to_string(&capabilities.modalities).unwrap_or_else(|_| "{}".to_string())
}

fn model_capabilities_from_row(row: &sqlx::sqlite::SqliteRow) -> ModelCapabilities {
    row.try_get::<String, _>("modalities_json")
        .ok()
        .filter(|text| !text.trim().is_empty())
        .and_then(|text| serde_json::from_str::<ModelModalities>(&text).ok())
        .map(|modalities| ModelCapabilities { modalities })
        .unwrap_or_default()
}
