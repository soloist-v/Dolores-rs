use crate::database::model::{GlobalToolCatalogData, InstalledMcpServer, McpServerCatalogData};
use crate::tools::{ToolIcon, ToolOrigin, ToolSchema, ToolView};
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool, Transaction};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone)]
pub struct GlobalToolCatalogStore {
    pool: SqlitePool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct ToolDirectoryServerMatch {
    pub server: McpServerCatalogData,
    pub tools: Vec<GlobalToolCatalogData>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerToolCatalogUpdate {
    Stale,
    Unchanged,
    Changed(i64),
}

impl GlobalToolCatalogStore {
    /// Read searchable metadata only when it still describes this configuration.
    pub async fn cached_tool_labels(&self, server: &InstalledMcpServer) -> anyhow::Result<Vec<(String,String)>> {
        Ok(sqlx::query_as("SELECT t.remote_name,t.description FROM global_tool_catalog t JOIN mcp_server_catalog s ON s.server_id=t.server_id WHERE t.server_id=? AND s.config_hash=? AND t.active=1 ORDER BY t.remote_name")
            .bind(&server.registration.id).bind(server_config_hash(server)?).fetch_all(&self.pool).await?)
    }
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    pub async fn generation(&self) -> anyhow::Result<i64> {
        Ok(sqlx::query_scalar(
            "SELECT catalog_generation FROM tool_directory_meta WHERE singleton = 1",
        )
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn sync_servers(&self, servers: &[InstalledMcpServer]) -> anyhow::Result<()> {
        for server in servers {
            let _ = self.sync_server(server).await?;
        }
        Ok(())
    }

    pub async fn replace_builtin_tools(
        &self,
        tools: &[GlobalToolCatalogData],
    ) -> anyhow::Result<Option<i64>> {
        let existing = sqlx::query(
            "SELECT remote_name, definition_hash FROM global_tool_catalog \
             WHERE source_kind = 'builtin' ORDER BY remote_name",
        )
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(|row| {
            (
                row.get::<String, _>("remote_name"),
                row.get::<String, _>("definition_hash"),
            )
        })
        .collect::<BTreeMap<_, _>>();
        let incoming = tools
            .iter()
            .map(|tool| (tool.remote_name.clone(), tool.definition_hash.clone()))
            .collect::<BTreeMap<_, _>>();
        if existing == incoming {
            return Ok(None);
        }

        let now = chrono::Utc::now().to_rfc3339();
        let mut tx = self.pool.begin().await?;
        let generation = next_generation(&mut tx).await?;
        sqlx::query("DELETE FROM global_tool_catalog WHERE source_kind = 'builtin'")
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "DELETE FROM tool_directory_fts WHERE row_kind = 'tool' AND server_id = '__builtin__'",
        )
        .execute(&mut *tx)
        .await?;
        for tool in tools {
            sqlx::query(
                r#"
                INSERT INTO global_tool_catalog (
                    origin_json, source_kind, server_id, remote_name, registered_name,
                    toolset, description, input_schema_json, annotations_json, emoji,
                    icons_json, definition_hash, active, discovered_at, updated_at,
                    last_success_at
                ) VALUES (?, 'builtin', '__builtin__', ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?, ?)
                "#,
            )
            .bind(serde_json::to_string(&tool.origin)?)
            .bind(&tool.remote_name)
            .bind(&tool.registered_name)
            .bind(&tool.toolset)
            .bind(&tool.description)
            .bind(serde_json::to_string(&tool.input_schema)?)
            .bind(serde_json::to_string(&tool.annotations)?)
            .bind(&tool.emoji)
            .bind(serde_json::to_string(&tool.icons)?)
            .bind(&tool.definition_hash)
            .bind(&now)
            .bind(&now)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT INTO tool_directory_fts \
                 (row_kind, row_key, server_id, name, description, tags) \
                 VALUES ('tool', ?, '__builtin__', ?, ?, '')",
            )
            .bind(&tool.remote_name)
            .bind(&tool.remote_name)
            .bind(&tool.description)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(Some(generation))
    }

    pub async fn sync_server(&self, server: &InstalledMcpServer) -> anyhow::Result<Option<i64>> {
        let config_hash = server_config_hash(server)?;
        let current = sqlx::query_scalar::<_, String>(
            "SELECT config_hash FROM mcp_server_catalog WHERE server_id = ?",
        )
        .bind(&server.registration.id)
        .fetch_optional(&self.pool)
        .await?;
        if current.as_deref() == Some(config_hash.as_str()) {
            return Ok(None);
        }

        let mut tx = self.pool.begin().await?;
        let generation = next_generation(&mut tx).await?;
        let existing = sqlx::query(
            "SELECT tool_count, status, last_attempt_at, last_success_at, last_error \
             FROM mcp_server_catalog WHERE server_id = ?",
        )
        .bind(&server.registration.id)
        .fetch_optional(&mut *tx)
        .await?;
        let tool_count = existing
            .as_ref()
            .map(|row| row.get::<i64, _>("tool_count"))
            .unwrap_or(0);
        let status = existing
            .as_ref()
            .map(|row| row.get::<String, _>("status"))
            .unwrap_or_else(|| "cached".to_string());
        let last_attempt_at = existing
            .as_ref()
            .and_then(|row| row.get::<Option<String>, _>("last_attempt_at"));
        let last_success_at = existing
            .as_ref()
            .and_then(|row| row.get::<Option<String>, _>("last_success_at"));
        let last_error = existing
            .as_ref()
            .and_then(|row| row.get::<Option<String>, _>("last_error"));
        let normalized_name = normalize_name(&server.manifest.name);
        sqlx::query(
            r#"
            INSERT INTO mcp_server_catalog (
                server_id, name, normalized_name, description, tags_json, icon, config_hash,
                enabled, status, catalog_generation, tool_count, allowed_agent_kinds_json,
                last_attempt_at, last_success_at, last_error
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(server_id) DO UPDATE SET
                name = excluded.name,
                normalized_name = excluded.normalized_name,
                description = excluded.description,
                tags_json = excluded.tags_json,
                icon = excluded.icon,
                config_hash = excluded.config_hash,
                enabled = excluded.enabled,
                status = excluded.status,
                catalog_generation = excluded.catalog_generation,
                tool_count = excluded.tool_count,
                allowed_agent_kinds_json = excluded.allowed_agent_kinds_json,
                last_attempt_at = excluded.last_attempt_at,
                last_success_at = excluded.last_success_at,
                last_error = excluded.last_error
            "#,
        )
        .bind(&server.registration.id)
        .bind(&server.manifest.name)
        .bind(&normalized_name)
        .bind(&server.manifest.description)
        .bind(serde_json::to_string(&server.manifest.tags)?)
        .bind(&server.manifest.icon)
        .bind(&config_hash)
        .bind(server.registration.enabled)
        .bind(status)
        .bind(generation)
        .bind(tool_count)
        .bind(serde_json::to_string(
            &server.registration.allowed_agent_kinds,
        )?)
        .bind(last_attempt_at)
        .bind(last_success_at)
        .bind(last_error)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM tool_directory_fts WHERE row_kind = 'server' AND server_id = ?")
            .bind(&server.registration.id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO tool_directory_fts \
             (row_kind, row_key, server_id, name, description, tags) \
             VALUES ('server', ?, ?, ?, ?, ?)",
        )
        .bind(&server.registration.id)
        .bind(&server.registration.id)
        .bind(&server.manifest.name)
        .bind(&server.manifest.description)
        .bind(server.manifest.tags.join(" "))
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Some(generation))
    }

    pub async fn replace_server_tools(
        &self,
        server: &InstalledMcpServer,
        tools: &[GlobalToolCatalogData],
    ) -> anyhow::Result<Option<i64>> {
        let metadata_generation = self.sync_server(server).await?;
        match self.replace_server_tools_if_current(server, tools).await? {
            ServerToolCatalogUpdate::Changed(generation) => Ok(Some(generation)),
            ServerToolCatalogUpdate::Unchanged => Ok(metadata_generation),
            ServerToolCatalogUpdate::Stale => anyhow::bail!(
                "MCP server configuration changed while updating catalog: {}",
                server.registration.id
            ),
        }
    }

    pub async fn replace_server_tools_if_current(
        &self,
        server: &InstalledMcpServer,
        tools: &[GlobalToolCatalogData],
    ) -> anyhow::Result<ServerToolCatalogUpdate> {
        let expected_config_hash = server_config_hash(server)?;
        let mut tx = self.pool.begin().await?;
        let current_config_hash = sqlx::query_scalar::<_, String>(
            "SELECT config_hash FROM mcp_server_catalog WHERE server_id = ?",
        )
        .bind(&server.registration.id)
        .fetch_optional(&mut *tx)
        .await?;
        if current_config_hash.as_deref() != Some(expected_config_hash.as_str()) {
            return Ok(ServerToolCatalogUpdate::Stale);
        }

        let existing = sqlx::query(
            "SELECT remote_name, definition_hash FROM global_tool_catalog \
             WHERE server_id = ? AND active = 1 ORDER BY remote_name",
        )
        .bind(&server.registration.id)
        .fetch_all(&mut *tx)
        .await?
        .into_iter()
        .map(|row| {
            (
                row.get::<String, _>("remote_name"),
                row.get::<String, _>("definition_hash"),
            )
        })
        .collect::<BTreeMap<_, _>>();
        let incoming = tools
            .iter()
            .map(|tool| (tool.remote_name.clone(), tool.definition_hash.clone()))
            .collect::<BTreeMap<_, _>>();
        let changed = existing != incoming;
        let now = chrono::Utc::now().to_rfc3339();
        let generation = if changed {
            next_generation(&mut tx).await?
        } else {
            current_generation(&mut tx).await?
        };
        if changed {
            sqlx::query("DELETE FROM global_tool_catalog WHERE server_id = ?")
                .bind(&server.registration.id)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM tool_directory_fts WHERE row_kind = 'tool' AND server_id = ?")
                .bind(&server.registration.id)
                .execute(&mut *tx)
                .await?;
            for tool in tools {
                sqlx::query(
                    r#"
                    INSERT INTO global_tool_catalog (
                        origin_json, source_kind, server_id, remote_name, registered_name,
                        toolset, description, input_schema_json, annotations_json, emoji,
                        icons_json, definition_hash, active, discovered_at, updated_at,
                        last_success_at
                    ) VALUES (?, 'mcp', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?, ?)
                    "#,
                )
                .bind(serde_json::to_string(&tool.origin)?)
                .bind(&tool.server_id)
                .bind(&tool.remote_name)
                .bind(&tool.registered_name)
                .bind(&tool.toolset)
                .bind(&tool.description)
                .bind(serde_json::to_string(&tool.input_schema)?)
                .bind(serde_json::to_string(&tool.annotations)?)
                .bind(&tool.emoji)
                .bind(serde_json::to_string(&tool.icons)?)
                .bind(&tool.definition_hash)
                .bind(&now)
                .bind(&now)
                .bind(&now)
                .execute(&mut *tx)
                .await?;
                sqlx::query(
                    "INSERT INTO tool_directory_fts \
                     (row_kind, row_key, server_id, name, description, tags) \
                     VALUES ('tool', ?, ?, ?, ?, '')",
                )
                .bind(&tool.remote_name)
                .bind(&tool.server_id)
                .bind(&tool.remote_name)
                .bind(&tool.description)
                .execute(&mut *tx)
                .await?;
            }
        }
        sqlx::query(
            "UPDATE mcp_server_catalog SET status = 'ready', catalog_generation = ?, \
             tool_count = ?, last_attempt_at = ?, last_success_at = ?, last_error = NULL \
             WHERE server_id = ?",
        )
        .bind(generation)
        .bind(tools.len() as i64)
        .bind(&now)
        .bind(&now)
        .bind(&server.registration.id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(if changed {
            ServerToolCatalogUpdate::Changed(generation)
        } else {
            ServerToolCatalogUpdate::Unchanged
        })
    }

    pub async fn record_server_error(&self, server_id: &str, error: &str) -> anyhow::Result<()> {
        sqlx::query(
            "UPDATE mcp_server_catalog SET status = 'error', last_attempt_at = ?, last_error = ? \
             WHERE server_id = ?",
        )
        .bind(chrono::Utc::now().to_rfc3339())
        .bind(error)
        .bind(server_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn delete_server(&self, server_id: &str) -> anyhow::Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM global_tool_catalog WHERE server_id = ?")
            .bind(server_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM mcp_server_catalog WHERE server_id = ?")
            .bind(server_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM tool_directory_fts WHERE server_id = ?")
            .bind(server_id)
            .execute(&mut *tx)
            .await?;
        next_generation(&mut tx).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn search(
        &self,
        query: &str,
        allowed_server_ids: &BTreeSet<String>,
        limit: usize,
    ) -> anyhow::Result<Vec<ToolDirectoryServerMatch>> {
        let expression = fts_expression(query);
        if expression.is_empty() || allowed_server_ids.is_empty() {
            return Ok(Vec::new());
        }
        let rows = sqlx::query(
            "SELECT row_kind, row_key, server_id FROM tool_directory_fts \
             WHERE tool_directory_fts MATCH ? ORDER BY bm25(tool_directory_fts), server_id, row_key \
             LIMIT ?",
        )
        .bind(expression)
        .bind((limit.clamp(1, 20) * 8) as i64)
        .fetch_all(&self.pool)
        .await?;
        let mut matches = BTreeMap::<String, BTreeSet<String>>::new();
        for row in rows {
            let server_id: String = row.get("server_id");
            if !allowed_server_ids.contains(&server_id) {
                continue;
            }
            let entry = matches.entry(server_id).or_default();
            if row.get::<String, _>("row_kind") == "tool" {
                entry.insert(row.get("row_key"));
            }
            if matches.len() >= limit.clamp(1, 20) {
                break;
            }
        }
        let mut output = Vec::with_capacity(matches.len());
        for (server_id, tool_names) in matches {
            let Some(server) = self.server(&server_id).await? else {
                continue;
            };
            let tools = self.tools_by_names(&server_id, &tool_names).await?;
            output.push(ToolDirectoryServerMatch { server, tools });
        }
        Ok(output)
    }

    pub async fn list_servers(
        &self,
        after: Option<(&str, &str)>,
        allowed_server_ids: &BTreeSet<String>,
        excluded_server_ids: &BTreeSet<String>,
        limit: usize,
    ) -> anyhow::Result<Vec<McpServerCatalogData>> {
        if allowed_server_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut query = QueryBuilder::<Sqlite>::new(
            "SELECT server_id, name, normalized_name, description, tags_json, icon, enabled, \
             status, catalog_generation, tool_count, allowed_agent_kinds_json, last_attempt_at, \
             last_success_at, last_error FROM mcp_server_catalog WHERE enabled = 1 AND server_id IN (",
        );
        let mut separated = query.separated(", ");
        for server_id in allowed_server_ids {
            separated.push_bind(server_id);
        }
        separated.push_unseparated(")");
        if !excluded_server_ids.is_empty() {
            query.push(" AND server_id NOT IN (");
            let mut separated = query.separated(", ");
            for server_id in excluded_server_ids {
                separated.push_bind(server_id);
            }
            separated.push_unseparated(")");
        }
        if let Some((name, server_id)) = after {
            query
                .push(" AND (normalized_name > ")
                .push_bind(name)
                .push(" OR (normalized_name = ")
                .push_bind(name)
                .push(" AND server_id > ")
                .push_bind(server_id)
                .push("))");
        }
        query
            .push(" ORDER BY normalized_name, server_id LIMIT ")
            .push_bind(limit.clamp(1, 21) as i64);
        query
            .build()
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(row_to_server)
            .collect()
    }

    async fn server(&self, server_id: &str) -> anyhow::Result<Option<McpServerCatalogData>> {
        sqlx::query(
            "SELECT server_id, name, normalized_name, description, tags_json, icon, enabled, \
             status, catalog_generation, tool_count, allowed_agent_kinds_json, last_attempt_at, \
             last_success_at, last_error FROM mcp_server_catalog WHERE server_id = ?",
        )
        .bind(server_id)
        .fetch_optional(&self.pool)
        .await?
        .map(row_to_server)
        .transpose()
    }

    async fn tools_by_names(
        &self,
        server_id: &str,
        names: &BTreeSet<String>,
    ) -> anyhow::Result<Vec<GlobalToolCatalogData>> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let mut query = QueryBuilder::<Sqlite>::new(
            "SELECT origin_json, server_id, remote_name, registered_name, toolset, description, \
             input_schema_json, annotations_json, emoji, icons_json, definition_hash, active \
             FROM global_tool_catalog WHERE server_id = ",
        );
        query.push_bind(server_id).push(" AND remote_name IN (");
        let mut separated = query.separated(", ");
        for name in names {
            separated.push_bind(name);
        }
        separated.push_unseparated(") ORDER BY remote_name");
        query
            .build()
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(row_to_tool)
            .collect()
    }
}

pub fn server_config_hash(server: &InstalledMcpServer) -> anyhow::Result<String> {
    Ok(definition_hash(&serde_json::to_value((
        &server.manifest,
        &server.registration,
    ))?))
}

pub fn builtin_catalog_tools(registry: &ToolView) -> Vec<GlobalToolCatalogData> {
    registry
        .iter()
        .filter_map(|(_, tool)| {
            let origin = tool.origin();
            if !matches!(origin, ToolOrigin::BuiltIn { .. }) {
                return None;
            }
            Some(builtin_catalog_tool(
                origin,
                tool.schema(),
                tool.toolset(),
                tool.emoji(),
                tool.icons().unwrap_or_default().to_vec(),
            ))
        })
        .collect()
}

pub(super) fn builtin_catalog_tool(
    origin: ToolOrigin,
    schema: ToolSchema,
    toolset: &str,
    emoji: &str,
    icons: Vec<ToolIcon>,
) -> GlobalToolCatalogData {
    let descriptor = serde_json::json!({
        "origin": origin,
        "name": schema.name,
        "description": schema.description,
        "input_schema": schema.parameters,
        "emoji": emoji,
        "icons": icons,
        "build": env!("CARGO_PKG_VERSION"),
    });
    GlobalToolCatalogData {
        origin,
        server_id: "__builtin__".to_string(),
        remote_name: schema.name.clone(),
        registered_name: schema.name,
        toolset: toolset.to_string(),
        description: schema.description,
        input_schema: schema.parameters,
        annotations: serde_json::json!({}),
        emoji: emoji.to_string(),
        icons,
        definition_hash: definition_hash(&descriptor),
        active: true,
    }
}

pub fn definition_hash(value: &serde_json::Value) -> String {
    blake3::hash(serde_json::to_string(value).unwrap_or_default().as_bytes())
        .to_hex()
        .to_string()
}

fn normalize_name(value: &str) -> String {
    value.trim().to_lowercase()
}

fn fts_expression(query: &str) -> String {
    query
        .split_whitespace()
        .filter(|part| !part.is_empty())
        .map(|part| format!("\"{}\"*", part.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" ")
}

async fn next_generation(tx: &mut Transaction<'_, Sqlite>) -> anyhow::Result<i64> {
    sqlx::query(
        "UPDATE tool_directory_meta SET catalog_generation = catalog_generation + 1 \
         WHERE singleton = 1",
    )
    .execute(&mut **tx)
    .await?;
    current_generation(tx).await
}

async fn current_generation(tx: &mut Transaction<'_, Sqlite>) -> anyhow::Result<i64> {
    Ok(
        sqlx::query_scalar(
            "SELECT catalog_generation FROM tool_directory_meta WHERE singleton = 1",
        )
        .fetch_one(&mut **tx)
        .await?,
    )
}

fn row_to_server(row: sqlx::sqlite::SqliteRow) -> anyhow::Result<McpServerCatalogData> {
    Ok(McpServerCatalogData {
        server_id: row.try_get("server_id")?,
        name: row.try_get("name")?,
        normalized_name: row.try_get("normalized_name")?,
        description: row.try_get("description")?,
        tags: serde_json::from_str(&row.try_get::<String, _>("tags_json")?)?,
        icon: row.try_get("icon")?,
        enabled: row.try_get("enabled")?,
        status: row.try_get("status")?,
        catalog_generation: row.try_get("catalog_generation")?,
        tool_count: row.try_get::<i64, _>("tool_count")? as usize,
        allowed_agent_kinds: serde_json::from_str(
            &row.try_get::<String, _>("allowed_agent_kinds_json")?,
        )?,
        last_attempt_at: row.try_get("last_attempt_at")?,
        last_success_at: row.try_get("last_success_at")?,
        last_error: row.try_get("last_error")?,
    })
}

fn row_to_tool(row: sqlx::sqlite::SqliteRow) -> anyhow::Result<GlobalToolCatalogData> {
    Ok(GlobalToolCatalogData {
        origin: serde_json::from_str(&row.try_get::<String, _>("origin_json")?)?,
        server_id: row.try_get("server_id")?,
        remote_name: row.try_get("remote_name")?,
        registered_name: row.try_get("registered_name")?,
        toolset: row.try_get("toolset")?,
        description: row.try_get("description")?,
        input_schema: serde_json::from_str(&row.try_get::<String, _>("input_schema_json")?)?,
        annotations: serde_json::from_str(&row.try_get::<String, _>("annotations_json")?)?,
        emoji: row.try_get("emoji")?,
        icons: serde_json::from_str(&row.try_get::<String, _>("icons_json")?)?,
        definition_hash: row.try_get("definition_hash")?,
        active: row.try_get("active")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::crud::open_sqlite_pool;
    use crate::database::model::{
        AgentKind, McpServerManifest, McpServerRegistration, McpServerSpec, StreamableHttpMcpCfg,
        create_tool_directory_schema,
    };
    use crate::tools::ToolOrigin;
    use serde_json::{Value, json};

    fn installed_server() -> InstalledMcpServer {
        InstalledMcpServer {
            manifest: McpServerManifest::new(
                "github".into(),
                "GitHub".into(),
                "Repository hosting".into(),
                vec!["git".into(), "issues".into()],
                McpServerSpec::StreamableHttp(StreamableHttpMcpCfg {
                    url: "https://example.com/mcp".into(),
                    headers: BTreeMap::new(),
                    credential: None,
                }),
            ),
            registration: McpServerRegistration::new_unpersisted("github".into()),
        }
    }

    fn issue_tool() -> GlobalToolCatalogData {
        let origin = ToolOrigin::Mcp {
            server_id: "github".into(),
            remote_tool_name: "create_issue".into(),
        };
        let descriptor = json!({
            "origin": origin,
            "name": "mcp__github__create_issue",
            "description": "Create repository issues"
        });
        GlobalToolCatalogData {
            origin,
            server_id: "github".into(),
            remote_name: "create_issue".into(),
            registered_name: "mcp__github__create_issue".into(),
            toolset: "mcp".into(),
            description: "Create repository issues".into(),
            input_schema: json!({"type": "object"}),
            annotations: Value::Null,
            emoji: "mcp".into(),
            icons: Vec::new(),
            definition_hash: definition_hash(&descriptor),
            active: true,
        }
    }

    #[tokio::test]
    async fn catalog_generation_changes_only_when_directory_content_changes() {
        let temp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&temp.path().join("catalog.db"))
            .await
            .unwrap();
        create_tool_directory_schema(&pool).await.unwrap();
        let store = GlobalToolCatalogStore::new(pool);
        let server = installed_server();

        store.sync_server(&server).await.unwrap();
        let manifest_generation = store.generation().await.unwrap();
        store.sync_server(&server).await.unwrap();
        assert_eq!(store.generation().await.unwrap(), manifest_generation);

        store
            .replace_server_tools(&server, &[issue_tool()])
            .await
            .unwrap();
        let tool_generation = store.generation().await.unwrap();
        assert!(tool_generation > manifest_generation);
        store
            .replace_server_tools(&server, &[issue_tool()])
            .await
            .unwrap();
        assert_eq!(store.generation().await.unwrap(), tool_generation);
    }

    #[tokio::test]
    async fn stale_server_definition_cannot_replace_current_tools() {
        let temp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&temp.path().join("catalog.db"))
            .await
            .unwrap();
        create_tool_directory_schema(&pool).await.unwrap();
        let store = GlobalToolCatalogStore::new(pool.clone());
        let stale_server = installed_server();
        store
            .replace_server_tools(&stale_server, &[issue_tool()])
            .await
            .unwrap();

        let mut current_server = stale_server.clone();
        current_server.manifest.description = "new configuration".to_string();
        store.sync_server(&current_server).await.unwrap();
        let generation = store.generation().await.unwrap();

        let outcome = store
            .replace_server_tools_if_current(&stale_server, &[])
            .await
            .unwrap();
        assert_eq!(outcome, ServerToolCatalogUpdate::Stale);
        assert_eq!(store.generation().await.unwrap(), generation);
        let tool_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM global_tool_catalog WHERE server_id = 'github'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(tool_count, 1);
    }

    #[tokio::test]
    async fn search_and_list_use_cached_catalog_and_filters() {
        let temp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&temp.path().join("catalog.db"))
            .await
            .unwrap();
        create_tool_directory_schema(&pool).await.unwrap();
        let store = GlobalToolCatalogStore::new(pool);
        let server = installed_server();
        store
            .replace_server_tools(&server, &[issue_tool()])
            .await
            .unwrap();
        let allowed = BTreeSet::from(["github".to_string()]);

        let matches = store.search("issues", &allowed, 10).await.unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].server.server_id, "github");
        assert_eq!(matches[0].tools[0].remote_name, "create_issue");

        let listed = store
            .list_servers(None, &allowed, &BTreeSet::new(), 10)
            .await
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert!(listed[0].allowed_agent_kinds.contains(&AgentKind::Main));
        let excluded = store
            .list_servers(None, &allowed, &allowed, 10)
            .await
            .unwrap();
        assert!(excluded.is_empty());
    }

    #[tokio::test]
    async fn builtin_catalog_replacement_is_hash_aware() {
        let temp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&temp.path().join("catalog.db"))
            .await
            .unwrap();
        create_tool_directory_schema(&pool).await.unwrap();
        let store = GlobalToolCatalogStore::new(pool.clone());
        let tool = GlobalToolCatalogData {
            origin: ToolOrigin::BuiltIn {
                tool_name: "read_file".to_string(),
            },
            server_id: "__builtin__".to_string(),
            remote_name: "read_file".to_string(),
            registered_name: "read_file".to_string(),
            toolset: "base".to_string(),
            description: "Read a file".to_string(),
            input_schema: json!({"type": "object"}),
            annotations: json!({}),
            emoji: "file".to_string(),
            icons: Vec::new(),
            definition_hash: "v1".to_string(),
            active: true,
        };

        let first = store.replace_builtin_tools(&[tool.clone()]).await.unwrap();
        assert!(first.is_some());
        assert_eq!(store.replace_builtin_tools(&[tool]).await.unwrap(), None);
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM global_tool_catalog WHERE source_kind = 'builtin'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 1);
    }
}

pub fn catalog_tools_from_discovered(
    discovered: &crate::tools::mcp::DiscoveredMcpServer,
) -> Vec<GlobalToolCatalogData> {
    discovered
        .tools
        .iter()
        .map(|tool| {
            let schema = tool.handler.schema();
            let origin = tool.handler.origin();
            let icons = tool.handler.icons().unwrap_or_default().to_vec();
            let descriptor = serde_json::json!({
                "origin": origin,
                "name": schema.name,
                "description": schema.description,
                "input_schema": schema.parameters,
                "annotations": tool.annotations,
                "emoji": tool.handler.emoji(),
                "icons": icons,
            });
            GlobalToolCatalogData {
                origin,
                server_id: discovered.installed.registration.id.clone(),
                remote_name: tool.remote_name.clone(),
                registered_name: schema.name,
                toolset: tool.handler.toolset().to_string(),
                description: schema.description,
                input_schema: schema.parameters,
                annotations: tool.annotations.clone(),
                emoji: tool.handler.emoji().to_string(),
                icons,
                definition_hash: definition_hash(&descriptor),
                active: true,
            }
        })
        .collect()
}
