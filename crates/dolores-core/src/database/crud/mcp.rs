use crate::database::model::{McpServerData, row_to_mcp_server};
use sqlx::SqlitePool;

impl McpServerData {
    pub async fn all(pool: &SqlitePool) -> sqlx::Result<Vec<McpServerData>> {
        let rows = sqlx::query(
            r#"
            SELECT id, name, enabled, transport, command, args_json, cwd, env_json,
                   url, headers_json, auth, timeout_ms, connect_timeout_ms,
                   tools_include_json, tools_exclude_json, expose, source, metadata_json,
                   allowed_agent_kinds_json
            FROM mcp_servers
            ORDER BY name ASC
            "#,
        )
        .fetch_all(pool)
        .await?;
        Ok(rows.into_iter().map(row_to_mcp_server).collect())
    }
    pub async fn get_mcp_server_by_name(
        pool: &SqlitePool,
        name: impl AsRef<str>,
    ) -> sqlx::Result<Option<McpServerData>> {
        let row = sqlx::query(
            r#"
            SELECT id, name, enabled, transport, command, args_json, cwd, env_json,
                   url, headers_json, auth, timeout_ms, connect_timeout_ms,
                   tools_include_json, tools_exclude_json, expose, source, metadata_json,
                   allowed_agent_kinds_json
            FROM mcp_servers
            WHERE name = ?
            "#,
        )
        .bind(name.as_ref())
        .fetch_optional(pool)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        Ok(Some(row_to_mcp_server(row)))
    }
}
