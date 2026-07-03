use crate::database::model::{row_to_mcp_server, McpServerData};
use sqlx::SqlitePool;

impl McpServerData {
    pub async fn get_mcp_server_by_name(
        pool: &SqlitePool,
        name: impl AsRef<str>,
    ) -> anyhow::Result<Option<McpServerData>> {
        let row = sqlx::query(
            r#"
            SELECT id, name, enabled, transport, command, args_json, cwd, env_json,
                   url, headers_json, auth, timeout_ms, connect_timeout_ms,
                   tools_include_json, tools_exclude_json, expose, source, metadata_json
            FROM mcp_servers
            WHERE name = ?
            "#,
        )
        .bind(name.as_ref())
        .fetch_optional(pool)
        .await?;
        Ok(row.map(row_to_mcp_server))
    }
}
