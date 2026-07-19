use std::collections::{BTreeMap, BTreeSet};
use std::str::FromStr;

use crate::database::model::{AgentKind, McpServerAssignment, McpServerData, row_to_mcp_server};
use sqlx::SqlitePool;

impl McpServerData {
    pub async fn all(pool: &SqlitePool) -> sqlx::Result<Vec<McpServerData>> {
        let rows = sqlx::query(
            r#"
            SELECT id, name, enabled, transport, command, args_json, cwd, env_json,
                   url, headers_json, auth, timeout_ms, connect_timeout_ms,
                   tools_include_json, tools_exclude_json, expose, source, metadata_json
            FROM mcp_servers
            ORDER BY name ASC
            "#,
        )
        .fetch_all(pool)
        .await?;
        let assignments = sqlx::query_as::<_, (String, String)>(
            "SELECT server_id, agent_kind FROM mcp_server_agent_assignments",
        )
        .fetch_all(pool)
        .await?;
        let mut assignments_by_server = BTreeMap::<String, BTreeSet<AgentKind>>::new();
        for (server_id, value) in assignments {
            if let Ok(agent_kind) = AgentKind::from_str(&value) {
                let assignment = McpServerAssignment {
                    server_id,
                    agent_kind,
                };
                assignments_by_server
                    .entry(assignment.server_id)
                    .or_default()
                    .insert(assignment.agent_kind);
            }
        }
        Ok(rows
            .into_iter()
            .map(row_to_mcp_server)
            .map(|mut server| {
                server.allowed_agent_kinds =
                    assignments_by_server.remove(&server.id).unwrap_or_default();
                server
            })
            .collect())
    }
    pub async fn get_mcp_server_by_name(
        pool: &SqlitePool,
        name: impl AsRef<str>,
    ) -> sqlx::Result<Option<McpServerData>> {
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
        let Some(row) = row else {
            return Ok(None);
        };
        let mut server = row_to_mcp_server(row);
        server.allowed_agent_kinds =
            crate::database::model::load_allowed_agent_kinds(pool, &server.id).await?;
        Ok(Some(server))
    }
}
