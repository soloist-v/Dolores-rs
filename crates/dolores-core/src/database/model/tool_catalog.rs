use crate::database::model::Table;
use crate::tools::{ToolIcon, ToolOrigin};
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqlitePool, sqlite::SqliteRow};
use std::borrow::Borrow;
use std::fmt::Display;

pub const TOOL_CATALOG_TABLE_NAME: &str = "tool_catalog";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolCatalogData {
    pub origin: ToolOrigin,
    pub registered_name: String,
    pub emoji: String,
    pub icons: Vec<ToolIcon>,
    pub active: bool,
}

impl Table for ToolCatalogData {
    type PrimaryKey = String;

    fn table_name() -> &'static str {
        TOOL_CATALOG_TABLE_NAME
    }

    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS tool_catalog (
                origin_json TEXT PRIMARY KEY NOT NULL,
                registered_name TEXT NOT NULL,
                emoji TEXT NOT NULL,
                icons_json TEXT NOT NULL DEFAULT '[]',
                active INTEGER NOT NULL DEFAULT 1,
                first_seen_at TEXT NOT NULL,
                last_seen_at TEXT NOT NULL
            )
            "#,
        )
        .execute(pool)
        .await?;
        sqlx::query(
            "CREATE INDEX IF NOT EXISTS idx_tool_catalog_registered_name \
             ON tool_catalog(registered_name)",
        )
        .execute(pool)
        .await?;
        Ok(())
    }

    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
        let origin_json = serde_json::to_string(&self.origin)?;
        let icons_json = serde_json::to_string(&self.icons)?;
        let now = chrono::Utc::now().to_rfc3339();
        sqlx::query(
            r#"
            INSERT INTO tool_catalog (
                origin_json, registered_name, emoji, icons_json,
                active, first_seen_at, last_seen_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(origin_json) DO UPDATE SET
                registered_name = excluded.registered_name,
                emoji = excluded.emoji,
                icons_json = excluded.icons_json,
                active = excluded.active,
                last_seen_at = excluded.last_seen_at
            "#,
        )
        .bind(&origin_json)
        .bind(&self.registered_name)
        .bind(&self.emoji)
        .bind(icons_json)
        .bind(self.active)
        .bind(&now)
        .bind(&now)
        .execute(pool)
        .await?;
        Ok(origin_json)
    }

    async fn find_by_id<Q>(pool: &SqlitePool, id: &Q) -> anyhow::Result<Self>
    where
        Self::PrimaryKey: Borrow<Q>,
        Q: ?Sized + Sync + Display,
        for<'q> &'q Q: sqlx::Encode<'q, sqlx::Sqlite> + sqlx::Type<sqlx::Sqlite>,
    {
        let row = sqlx::query(
            "SELECT origin_json, registered_name, emoji, icons_json, active \
             FROM tool_catalog WHERE origin_json = ?",
        )
        .bind(id)
        .fetch_one(pool)
        .await?;
        row_to_tool_catalog(row)
    }

    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        let origin_json = serde_json::to_string(&self.origin)?;
        sqlx::query("DELETE FROM tool_catalog WHERE origin_json = ?")
            .bind(origin_json)
            .execute(pool)
            .await?;
        Ok(())
    }
}

pub(crate) fn row_to_tool_catalog(row: SqliteRow) -> anyhow::Result<ToolCatalogData> {
    Ok(ToolCatalogData {
        origin: serde_json::from_str(&row.try_get::<String, _>("origin_json")?)?,
        registered_name: row.try_get("registered_name")?,
        emoji: row.try_get("emoji")?,
        icons: serde_json::from_str(&row.try_get::<String, _>("icons_json")?)?,
        active: row.try_get("active")?,
    })
}
