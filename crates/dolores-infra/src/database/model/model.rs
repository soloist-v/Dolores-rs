use crate::database::crud::ensure_column;
use crate::database::model::Table;
use crate::model::{ApiProtocol, ModelCapabilities, ModelModalities};
use serde_json::{Map, Value};
use sqlx::{Encode, Row, Sqlite, SqlitePool, Type};
use std::borrow::Borrow;
use std::fmt::Display;

#[derive(Debug, Clone)]
pub struct ProviderData {
    pub id: String,
    pub name: String,
    pub icon_data: Vec<u8>,
    pub icon_media_type: String,
    pub base_url: String,
    pub key: String,
    pub api_protocol: ApiProtocol,
}

#[derive(Debug, Clone)]
pub struct ModelData {
    pub id: String,
    pub provider_id: String,
    pub name: String,
    pub api_model: String,
    pub api_protocol: ApiProtocol,
    pub capabilities: ModelCapabilities,
    pub is_default: bool,
    pub max_retries: usize,
    pub max_context_tokens: Option<usize>,
    pub max_completion_tokens: Option<usize>,
    pub max_parallel_tool_calls: usize,
    pub temperature: f64,
    pub additional_params_schema: Value,
    pub default_additional_params: Value,
}

impl Table for ProviderData {
    type PrimaryKey = String;

    fn table_name() -> &'static str {
        "providers"
    }

    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        let had_api_protocol = provider_has_column(pool, "api_protocol").await?;
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS providers (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL DEFAULT '',
                icon_data BLOB NOT NULL DEFAULT X'',
                icon_media_type TEXT NOT NULL DEFAULT '',
                base_url TEXT NOT NULL DEFAULT '',
                key TEXT NOT NULL DEFAULT '',
                api_protocol TEXT NOT NULL DEFAULT 'open_ai_chat_completions'
            );
            "#,
        )
        .execute(pool)
        .await?;
        ensure_column(pool, "providers", "icon_data", "BLOB NOT NULL DEFAULT X''").await?;
        ensure_column(
            pool,
            "providers",
            "icon_media_type",
            "TEXT NOT NULL DEFAULT ''",
        )
        .await?;
        ensure_column(
            pool,
            "providers",
            "api_protocol",
            "TEXT NOT NULL DEFAULT 'open_ai_chat_completions'",
        )
        .await?;
        if !had_api_protocol && model_has_api_protocol_column(pool).await? {
            sqlx::query(
                r#"
                UPDATE providers
                SET api_protocol = COALESCE(
                    (
                        SELECT models.api_protocol
                        FROM models
                        WHERE models.provider_id = providers.id
                          AND models.api_protocol IN (
                              'open_ai_responses',
                              'open_ai_chat_completions',
                              'anthropic_messages'
                          )
                        ORDER BY models.is_default DESC, models.id ASC
                        LIMIT 1
                    ),
                    api_protocol
                )
                "#,
            )
            .execute(pool)
            .await?;
        }
        if provider_has_legacy_icon_column(pool).await? {
            sqlx::query("ALTER TABLE providers DROP COLUMN icon")
                .execute(pool)
                .await?;
        }
        Ok(())
    }

    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
        sqlx::query(
            r#"
            INSERT INTO providers (id, name, icon_data, icon_media_type, base_url, key, api_protocol)
            VALUES (?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                icon_data = excluded.icon_data,
                icon_media_type = excluded.icon_media_type,
                base_url = excluded.base_url,
                key = excluded.key,
                api_protocol = excluded.api_protocol
            "#,
        )
        .bind(&self.id)
        .bind(&self.name)
        .bind(&self.icon_data)
        .bind(&self.icon_media_type)
        .bind(&self.base_url)
        .bind(&self.key)
        .bind(self.api_protocol.as_str())
        .execute(pool)
        .await?;
        Ok(self.id.clone())
    }

    async fn find_by_id<Q>(pool: &SqlitePool, id: &Q) -> anyhow::Result<Self>
    where
        Self::PrimaryKey: Borrow<Q>,
        Q: ?Sized + Sync + Display,
        for<'q> &'q Q: Encode<'q, Sqlite> + Type<Sqlite>,
    {
        let row = sqlx::query(
            "SELECT id, name, icon_data, icon_media_type, base_url, key, api_protocol FROM providers WHERE id = ?",
        )
            .bind(id)
            .fetch_one(pool)
            .await?;
        Ok(ProviderData {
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
    }

    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM providers WHERE id = ?")
            .bind(&self.id)
            .execute(pool)
            .await?;
        Ok(())
    }
}

async fn provider_has_legacy_icon_column(pool: &SqlitePool) -> anyhow::Result<bool> {
    provider_has_column(pool, "icon").await
}

async fn provider_has_column(pool: &SqlitePool, column: &str) -> anyhow::Result<bool> {
    let rows = sqlx::query("PRAGMA table_info(providers)")
        .fetch_all(pool)
        .await?;
    Ok(rows.iter().any(|row| {
        row.try_get::<String, _>("name")
            .is_ok_and(|name| name == column)
    }))
}

async fn model_has_api_protocol_column(pool: &SqlitePool) -> anyhow::Result<bool> {
    let rows = sqlx::query("PRAGMA table_info(models)")
        .fetch_all(pool)
        .await?;
    Ok(rows.iter().any(|row| {
        row.try_get::<String, _>("name")
            .is_ok_and(|name| name == "api_protocol")
    }))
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
                api_protocol TEXT NOT NULL DEFAULT 'open_ai_chat_completions',
                modalities_json TEXT NOT NULL DEFAULT '',
                is_default INTEGER NOT NULL DEFAULT 0,
                max_retries INTEGER NOT NULL DEFAULT 0,
                max_context_tokens INTEGER NOT NULL DEFAULT 0,
                max_completion_tokens INTEGER NOT NULL DEFAULT 0,
                max_parallel_tool_calls INTEGER NOT NULL DEFAULT 16,
                temperature REAL NOT NULL DEFAULT 0.7,
                additional_params_schema_json TEXT NOT NULL DEFAULT '{}',
                default_additional_params_json TEXT NOT NULL DEFAULT '{}',
                FOREIGN KEY(provider_id) REFERENCES providers(id) ON DELETE CASCADE
            );
            "#,
        )
        .execute(pool)
        .await?;
        // Databases created before `temperature` existed won't get it from
        // `CREATE TABLE IF NOT EXISTS` above, since that's a no-op once the
        // table already exists — backfill it for upgrades.
        ensure_column(pool, "models", "temperature", "REAL NOT NULL DEFAULT 0.7").await?;
        ensure_column(
            pool,
            "models",
            "api_protocol",
            "TEXT NOT NULL DEFAULT 'open_ai_chat_completions'",
        )
        .await?;
        ensure_column(
            pool,
            "models",
            "additional_params_schema_json",
            "TEXT NOT NULL DEFAULT '{}'",
        )
        .await?;
        ensure_column(
            pool,
            "models",
            "default_additional_params_json",
            "TEXT NOT NULL DEFAULT '{}'",
        )
        .await?;
        // `is_default` used to be a Main/Sub/Recovery bitmask. Normalize
        // legacy values to one global boolean default, preferring the old
        // Main bit and then using id as a stable tie-breaker.
        sqlx::query(
            r#"
            UPDATE models
            SET is_default = CASE
                WHEN id = (
                    SELECT id
                    FROM models
                    WHERE is_default != 0
                    ORDER BY CASE WHEN (is_default & 1) != 0 THEN 0 ELSE 1 END, id ASC
                    LIMIT 1
                ) THEN 1
                ELSE 0
            END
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
                (id, provider_id, name, api_model, api_protocol, modalities_json, is_default, max_retries,
                 max_context_tokens, max_completion_tokens, max_parallel_tool_calls, temperature,
                 additional_params_schema_json, default_additional_params_json)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                provider_id = excluded.provider_id,
                name = excluded.name,
                api_model = excluded.api_model,
                api_protocol = excluded.api_protocol,
                modalities_json = excluded.modalities_json,
                is_default = excluded.is_default,
                max_retries = excluded.max_retries,
                max_context_tokens = excluded.max_context_tokens,
                max_completion_tokens = excluded.max_completion_tokens,
                max_parallel_tool_calls = excluded.max_parallel_tool_calls,
                temperature = excluded.temperature,
                additional_params_schema_json = excluded.additional_params_schema_json,
                default_additional_params_json = excluded.default_additional_params_json
            "#,
        )
        .bind(&self.id)
        .bind(&self.provider_id)
        .bind(&self.name)
        .bind(&self.api_model)
        .bind(self.api_protocol.as_str())
        .bind(model_capabilities_json(&self.capabilities))
        .bind(self.is_default)
        .bind(self.max_retries as i64)
        .bind(optional_token_limit_to_db(self.max_context_tokens))
        .bind(optional_token_limit_to_db(self.max_completion_tokens))
        .bind(self.max_parallel_tool_calls as i64)
        .bind(self.temperature)
        .bind(json_object_to_string(&self.additional_params_schema))
        .bind(json_object_to_string(&self.default_additional_params))
        .execute(pool)
        .await?;
        Ok(self.id.clone())
    }

    async fn find_by_id<Q>(pool: &SqlitePool, id: &Q) -> anyhow::Result<Self>
    where
        Self::PrimaryKey: Borrow<Q>,
        Q: ?Sized + Sync + Display,
        for<'q> &'q Q: Encode<'q, Sqlite> + Type<Sqlite>,
    {
        let row = sqlx::query(
            r#"
            SELECT id, provider_id, name, api_model, api_protocol, modalities_json,
                   is_default, max_retries, max_context_tokens, max_completion_tokens,
                   max_parallel_tool_calls, temperature, additional_params_schema_json,
                   default_additional_params_json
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

pub fn row_to_model(row: sqlx::sqlite::SqliteRow) -> ModelData {
    ModelData {
        id: row.get("id"),
        provider_id: row.get("provider_id"),
        name: row.get("name"),
        api_model: row.get("api_model"),
        api_protocol: row
            .get::<String, _>("api_protocol")
            .parse()
            .unwrap_or_default(),
        capabilities: model_capabilities_from_row(&row),
        is_default: row
            .try_get::<i64, _>("is_default")
            .map(|value| value != 0)
            .unwrap_or(false),
        max_retries: row.try_get::<i64, _>("max_retries").unwrap_or(0).max(0) as usize,
        max_context_tokens: optional_token_limit_from_row(&row, "max_context_tokens"),
        max_completion_tokens: optional_token_limit_from_row(&row, "max_completion_tokens"),
        max_parallel_tool_calls: row
            .try_get::<i64, _>("max_parallel_tool_calls")
            .unwrap_or(16)
            .max(16) as usize,
        temperature: row.try_get::<f64, _>("temperature").unwrap_or(0.7),
        additional_params_schema: json_object_from_row(&row, "additional_params_schema_json"),
        default_additional_params: json_object_from_row(&row, "default_additional_params_json"),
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
    serde_json::to_string(capabilities).unwrap_or_else(|_| "{}".to_string())
}

fn model_capabilities_from_row(row: &sqlx::sqlite::SqliteRow) -> ModelCapabilities {
    row.try_get::<String, _>("modalities_json")
        .ok()
        .filter(|text| !text.trim().is_empty())
        .and_then(|text| {
            let value: Value = serde_json::from_str(&text).ok()?;
            if value.get("modalities").is_some() {
                serde_json::from_value(value).ok()
            } else {
                serde_json::from_value::<ModelModalities>(value)
                    .ok()
                    .map(|modalities| ModelCapabilities {
                        modalities,
                        ..Default::default()
                    })
            }
        })
        .unwrap_or_default()
}

fn json_object_to_string(value: &Value) -> String {
    match value.as_object() {
        Some(object) => serde_json::to_string(object).unwrap_or_else(|_| "{}".to_string()),
        None => "{}".to_string(),
    }
}

fn json_object_from_row(row: &sqlx::sqlite::SqliteRow, column: &str) -> Value {
    row.try_get::<String, _>(column)
        .ok()
        .filter(|text| !text.trim().is_empty())
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| Value::Object(Map::new()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::crud::open_sqlite_pool;

    fn sample_model(id: &str, temperature: f64) -> ModelData {
        ModelData {
            id: id.to_string(),
            provider_id: "provider-1".to_string(),
            name: "gpt-test".to_string(),
            api_model: "gpt-test".to_string(),
            api_protocol: ApiProtocol::OpenAiResponses,
            capabilities: ModelCapabilities::default(),
            is_default: false,
            max_retries: 3,
            max_context_tokens: Some(100_000),
            max_completion_tokens: Some(4_000),
            max_parallel_tool_calls: 4,
            temperature,
            additional_params_schema: serde_json::json!({
                "type": "object",
                "properties": { "reasoning": { "type": "object" } }
            }),
            default_additional_params: serde_json::json!({
                "reasoning": { "effort": "low" }
            }),
        }
    }

    #[tokio::test]
    async fn temperature_round_trips_through_upsert_and_find_by_id() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&tmp.path().join("data.sqlite"))
            .await
            .unwrap();
        ProviderData::create_schema(&pool).await.unwrap();
        ModelData::create_schema(&pool).await.unwrap();

        ProviderData {
            id: "provider-1".to_string(),
            name: "test".to_string(),
            icon_data: vec![1, 2, 3],
            icon_media_type: "image/png".to_string(),
            base_url: "https://example.com".to_string(),
            key: "key".to_string(),
            api_protocol: ApiProtocol::OpenAiResponses,
        }
        .upsert(&pool)
        .await
        .unwrap();

        let mut model = sample_model("model-1", 0.42);
        model.capabilities.web_search = crate::model::tools::SearchMode::Native;
        model.upsert(&pool).await.unwrap();

        let loaded = ModelData::find_by_id(&pool, &"model-1".to_string())
            .await
            .unwrap();
        assert_eq!(loaded.temperature, 0.42);
        assert_eq!(
            loaded.capabilities.web_search,
            crate::model::tools::SearchMode::Native
        );
        assert_eq!(loaded.api_protocol, ApiProtocol::OpenAiResponses);
        assert_eq!(
            ProviderData::find_by_id(&pool, &"provider-1".to_string())
                .await
                .unwrap()
                .icon_data,
            vec![1, 2, 3]
        );
        assert_eq!(
            ProviderData::find_by_id(&pool, &"provider-1".to_string())
                .await
                .unwrap()
                .icon_media_type,
            "image/png"
        );
        assert_eq!(
            ProviderData::find_by_id(&pool, &"provider-1".to_string())
                .await
                .unwrap()
                .api_protocol,
            ApiProtocol::OpenAiResponses
        );
        assert_eq!(loaded.additional_params_schema["type"], "object");
        assert_eq!(
            loaded.default_additional_params["reasoning"]["effort"],
            "low"
        );

        // Upserting again with a different temperature updates it in place.
        sample_model("model-1", 0.9).upsert(&pool).await.unwrap();
        let reloaded = ModelData::find_by_id(&pool, &"model-1".to_string())
            .await
            .unwrap();
        assert_eq!(reloaded.temperature, 0.9);
    }

    /// Simulates a database created before `temperature` existed: builds the
    /// `models` table by hand without that column, then checks that calling
    /// `create_schema` again (as happens on every app startup) backfills it
    /// via `ensure_column` instead of erroring out.
    #[tokio::test]
    async fn create_schema_backfills_temperature_on_pre_existing_tables() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&tmp.path().join("data.sqlite"))
            .await
            .unwrap();
        ProviderData::create_schema(&pool).await.unwrap();
        sqlx::query(
            r#"
            CREATE TABLE models (
                id TEXT PRIMARY KEY,
                provider_id TEXT NOT NULL,
                name TEXT NOT NULL DEFAULT '',
                api_model TEXT NOT NULL DEFAULT '',
                modalities_json TEXT NOT NULL DEFAULT '',
                is_default INTEGER NOT NULL DEFAULT 0,
                max_retries INTEGER NOT NULL DEFAULT 0,
                max_context_tokens INTEGER NOT NULL DEFAULT 0,
                max_completion_tokens INTEGER NOT NULL DEFAULT 0,
                max_parallel_tool_calls INTEGER NOT NULL DEFAULT 1
            );
            "#,
        )
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            r#"
            INSERT INTO models
                (id, provider_id, name, api_model, modalities_json, is_default, max_retries,
                 max_context_tokens, max_completion_tokens, max_parallel_tool_calls)
            VALUES ('legacy-model', 'provider-1', 'legacy', 'legacy', '', 0, 0, 0, 0, 1)
            "#,
        )
        .execute(&pool)
        .await
        .unwrap();

        ModelData::create_schema(&pool).await.unwrap();

        let legacy_protocol: String =
            sqlx::query_scalar("SELECT api_protocol FROM models WHERE id = 'legacy-model'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(legacy_protocol, ApiProtocol::OpenAiChatCompletions.as_str());

        sample_model("model-1", 0.3).upsert(&pool).await.unwrap();
        let loaded = ModelData::find_by_id(&pool, "model-1").await.unwrap();
        assert_eq!(loaded.temperature, 0.3);
    }

    #[tokio::test]
    async fn create_schema_backfills_provider_icon_data_on_pre_existing_tables() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&tmp.path().join("data.sqlite"))
            .await
            .unwrap();
        sqlx::query(
            r#"
            CREATE TABLE providers (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL DEFAULT '',
                icon TEXT NOT NULL DEFAULT '',
                base_url TEXT NOT NULL DEFAULT '',
                key TEXT NOT NULL DEFAULT ''
            );
            "#,
        )
        .execute(&pool)
        .await
        .unwrap();

        ProviderData::create_schema(&pool).await.unwrap();
        let columns = sqlx::query("PRAGMA table_info(providers)")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert!(!columns.iter().any(|row| {
            row.try_get::<String, _>("name")
                .is_ok_and(|name| name == "icon")
        }));
        ProviderData {
            id: "provider-1".to_string(),
            name: "provider".to_string(),
            icon_data: vec![1, 2, 3],
            icon_media_type: "image/png".to_string(),
            base_url: String::new(),
            key: String::new(),
            api_protocol: ApiProtocol::default(),
        }
        .upsert(&pool)
        .await
        .unwrap();

        assert_eq!(
            ProviderData::find_by_id(&pool, "provider-1")
                .await
                .unwrap()
                .icon_data,
            vec![1, 2, 3]
        );
    }

    #[tokio::test]
    async fn create_schema_backfills_provider_api_protocol_from_existing_models() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&tmp.path().join("data.sqlite"))
            .await
            .unwrap();
        sqlx::query(
            r#"
            CREATE TABLE providers (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL DEFAULT '',
                icon_data BLOB NOT NULL DEFAULT X'',
                icon_media_type TEXT NOT NULL DEFAULT '',
                base_url TEXT NOT NULL DEFAULT '',
                key TEXT NOT NULL DEFAULT ''
            );
            CREATE TABLE models (
                id TEXT PRIMARY KEY,
                provider_id TEXT NOT NULL,
                api_protocol TEXT NOT NULL DEFAULT 'open_ai_chat_completions',
                is_default INTEGER NOT NULL DEFAULT 0
            );
            INSERT INTO providers (id, name) VALUES ('provider-1', 'Anthropic');
            INSERT INTO models (id, provider_id, api_protocol, is_default)
            VALUES ('claude', 'provider-1', 'anthropic_messages', 1);
            "#,
        )
        .execute(&pool)
        .await
        .unwrap();

        ProviderData::create_schema(&pool).await.unwrap();

        let provider = ProviderData::find_by_id(&pool, "provider-1").await.unwrap();
        assert_eq!(provider.api_protocol, ApiProtocol::AnthropicMessages);
    }

    #[tokio::test]
    async fn create_schema_normalizes_legacy_default_bitmask() {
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
            api_protocol: ApiProtocol::default(),
        }
        .upsert(&pool)
        .await
        .unwrap();

        sqlx::query(
            r#"
            INSERT INTO models
                (id, provider_id, name, api_model, modalities_json, is_default)
            VALUES
                ('sub-default', 'provider-1', '', '', '', 2),
                ('main-default', 'provider-1', '', '', '', 1),
                ('recovery-default', 'provider-1', '', '', '', 4)
            "#,
        )
        .execute(&pool)
        .await
        .unwrap();

        ModelData::create_schema(&pool).await.unwrap();

        let defaults: Vec<String> =
            sqlx::query_scalar("SELECT id FROM models WHERE is_default = 1 ORDER BY id")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(defaults, vec!["main-default"]);
    }
}
