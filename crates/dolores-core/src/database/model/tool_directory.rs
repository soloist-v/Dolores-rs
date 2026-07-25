use crate::database::model::AgentKind;
use crate::tools::{ToolIcon, ToolOrigin};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::SqlitePool;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct McpServerCatalogData {
    pub server_id: String,
    pub name: String,
    pub normalized_name: String,
    pub description: String,
    pub tags: Vec<String>,
    pub icon: Option<String>,
    pub enabled: bool,
    pub status: String,
    pub catalog_generation: i64,
    pub tool_count: usize,
    pub allowed_agent_kinds: Vec<AgentKind>,
    pub last_attempt_at: Option<String>,
    pub last_success_at: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GlobalToolCatalogData {
    pub origin: ToolOrigin,
    pub server_id: String,
    pub remote_name: String,
    pub registered_name: String,
    pub toolset: String,
    pub description: String,
    pub input_schema: Value,
    pub annotations: Value,
    pub emoji: String,
    pub icons: Vec<ToolIcon>,
    pub definition_hash: String,
    pub active: bool,
}

pub async fn create_tool_directory_schema(pool: &SqlitePool) -> anyhow::Result<()> {
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS tool_directory_meta (
            singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
            catalog_generation INTEGER NOT NULL
        )
        "#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "INSERT OR IGNORE INTO tool_directory_meta (singleton, catalog_generation) VALUES (1, 0)",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS mcp_server_catalog (
            server_id TEXT PRIMARY KEY NOT NULL,
            name TEXT NOT NULL,
            normalized_name TEXT NOT NULL,
            description TEXT NOT NULL,
            tags_json TEXT NOT NULL,
            icon TEXT,
            config_hash TEXT NOT NULL,
            enabled INTEGER NOT NULL,
            status TEXT NOT NULL,
            catalog_generation INTEGER NOT NULL,
            tool_count INTEGER NOT NULL,
            allowed_agent_kinds_json TEXT NOT NULL,
            last_attempt_at TEXT,
            last_success_at TEXT,
            last_error TEXT
        )
        "#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_mcp_server_catalog_order \
         ON mcp_server_catalog(normalized_name, server_id)",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS global_tool_catalog (
            origin_json TEXT PRIMARY KEY NOT NULL,
            source_kind TEXT NOT NULL,
            server_id TEXT NOT NULL,
            remote_name TEXT NOT NULL,
            registered_name TEXT NOT NULL,
            toolset TEXT NOT NULL,
            description TEXT NOT NULL,
            input_schema_json TEXT NOT NULL,
            annotations_json TEXT NOT NULL,
            emoji TEXT NOT NULL,
            icons_json TEXT NOT NULL,
            definition_hash TEXT NOT NULL,
            active INTEGER NOT NULL,
            discovered_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            last_success_at TEXT,
            UNIQUE(server_id, remote_name)
        )
        "#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_global_tool_catalog_server \
         ON global_tool_catalog(server_id, active, remote_name)",
    )
    .execute(pool)
    .await?;

    sqlx::query(
        r#"
        CREATE VIRTUAL TABLE IF NOT EXISTS tool_directory_fts USING fts5(
            row_kind UNINDEXED,
            row_key UNINDEXED,
            server_id UNINDEXED,
            name,
            description,
            tags
        )
        "#,
    )
    .execute(pool)
    .await?;
    Ok(())
}
