use std::borrow::Borrow;
use std::collections::BTreeSet;
use std::fmt::Display;
use std::str::FromStr;

use crate::database::model::{AgentKind, Table};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Encode, Row, Sqlite, SqlitePool, Type};
use strum::{AsRefStr, EnumString};

#[derive(Debug, Clone)]
pub struct McpServerData {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub transport: McpServerTransport,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub env: Value,
    pub url: Option<String>,
    pub headers: Value,
    pub auth: Option<String>,
    pub timeout_ms: Option<u64>,
    pub connect_timeout_ms: Option<u64>,
    pub tools_include: Vec<String>,
    pub tools_exclude: Vec<String>,
    pub expose: McpToolExposeMode,
    pub source: String,
    pub metadata: Value,
    pub allowed_agent_kinds: BTreeSet<AgentKind>,
}

#[derive(Debug, Clone)]
pub struct McpServerAssignment {
    pub server_id: String,
    pub agent_kind: AgentKind,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, AsRefStr, EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum McpServerTransport {
    #[default]
    Stdio,
    #[strum(
        serialize = "streamable_http",
        serialize = "http",
        serialize = "streamable-http"
    )]
    StreamableHttp,
    Sse,
    Unknown,
}

impl McpServerTransport {
    pub fn as_str(&self) -> &str {
        self.as_ref()
    }

    pub fn from_str(value: &str) -> Self {
        value.trim().parse().unwrap_or(Self::Unknown)
    }
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, AsRefStr, EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum McpToolExposeMode {
    #[default]
    Direct,
    Proxy,
    Unknown,
}

impl McpToolExposeMode {
    pub fn as_str(&self) -> &str {
        self.as_ref()
    }

    pub fn from_str(value: &str) -> Self {
        value.trim().parse().unwrap_or(Self::Unknown)
    }
}

impl Table for McpServerData {
    type PrimaryKey = String;

    fn table_name() -> &'static str {
        "mcp_servers"
    }

    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS mcp_servers (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL UNIQUE,
                enabled INTEGER NOT NULL DEFAULT 1,
                transport TEXT NOT NULL DEFAULT 'stdio',
                command TEXT,
                args_json TEXT NOT NULL DEFAULT '[]',
                cwd TEXT,
                env_json TEXT NOT NULL DEFAULT '{}',
                url TEXT,
                headers_json TEXT NOT NULL DEFAULT '{}',
                auth TEXT,
                timeout_ms INTEGER,
                connect_timeout_ms INTEGER,
                tools_include_json TEXT NOT NULL DEFAULT '[]',
                tools_exclude_json TEXT NOT NULL DEFAULT '[]',
                expose TEXT NOT NULL DEFAULT 'direct',
                source TEXT NOT NULL DEFAULT 'user',
                metadata_json TEXT NOT NULL DEFAULT '{}'
            );
            "#,
        )
        .execute(pool)
        .await?;

        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS mcp_server_agent_assignments (
                server_id TEXT NOT NULL,
                agent_kind TEXT NOT NULL,
                PRIMARY KEY (server_id, agent_kind),
                FOREIGN KEY (server_id) REFERENCES mcp_servers(id) ON DELETE CASCADE
            );
            "#,
        )
        .execute(pool)
        .await?;

        // Servers created before agent assignments existed keep the historical
        // behavior: they are available to main and sub agents, but not recovery.
        // The NOT EXISTS guard is per server so an explicit non-default
        // assignment is never expanded on a later startup.
        sqlx::query(
            r#"
            INSERT OR IGNORE INTO mcp_server_agent_assignments (server_id, agent_kind)
            SELECT servers.id, defaults.agent_kind
            FROM mcp_servers AS servers
            CROSS JOIN (
                SELECT 'main' AS agent_kind
                UNION ALL SELECT 'sub'
            ) AS defaults
            WHERE NOT EXISTS (
                SELECT 1
                FROM mcp_server_agent_assignments AS assignments
                WHERE assignments.server_id = servers.id
            )
            "#,
        )
        .execute(pool)
        .await?;
        Ok(())
    }

    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
        let mut transaction = pool.begin().await?;
        sqlx::query(
            r#"
            INSERT INTO mcp_servers
                (id, name, enabled, transport, command, args_json, cwd, env_json,
                 url, headers_json, auth, timeout_ms, connect_timeout_ms,
                 tools_include_json, tools_exclude_json, expose, source, metadata_json)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                enabled = excluded.enabled,
                transport = excluded.transport,
                command = excluded.command,
                args_json = excluded.args_json,
                cwd = excluded.cwd,
                env_json = excluded.env_json,
                url = excluded.url,
                headers_json = excluded.headers_json,
                auth = excluded.auth,
                timeout_ms = excluded.timeout_ms,
                connect_timeout_ms = excluded.connect_timeout_ms,
                tools_include_json = excluded.tools_include_json,
                tools_exclude_json = excluded.tools_exclude_json,
                expose = excluded.expose,
                source = excluded.source,
                metadata_json = excluded.metadata_json
            "#,
        )
        .bind(&self.id)
        .bind(&self.name)
        .bind(if self.enabled { 1_i64 } else { 0_i64 })
        .bind(self.transport.as_str())
        .bind(&self.command)
        .bind(serde_json::to_string(&self.args)?)
        .bind(&self.cwd)
        .bind(serde_json::to_string(&self.env)?)
        .bind(&self.url)
        .bind(serde_json::to_string(&self.headers)?)
        .bind(&self.auth)
        .bind(self.timeout_ms.map(|value| value as i64))
        .bind(self.connect_timeout_ms.map(|value| value as i64))
        .bind(serde_json::to_string(&self.tools_include)?)
        .bind(serde_json::to_string(&self.tools_exclude)?)
        .bind(self.expose.as_str())
        .bind(&self.source)
        .bind(serde_json::to_string(&self.metadata)?)
        .execute(&mut *transaction)
        .await?;

        sqlx::query("DELETE FROM mcp_server_agent_assignments WHERE server_id = ?")
            .bind(&self.id)
            .execute(&mut *transaction)
            .await?;
        for agent_kind in &self.allowed_agent_kinds {
            sqlx::query(
                "INSERT INTO mcp_server_agent_assignments (server_id, agent_kind) VALUES (?, ?)",
            )
            .bind(&self.id)
            .bind(agent_kind.as_ref())
            .execute(&mut *transaction)
            .await?;
        }
        transaction.commit().await?;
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
            SELECT id, name, enabled, transport, command, args_json, cwd, env_json,
                   url, headers_json, auth, timeout_ms, connect_timeout_ms,
                   tools_include_json, tools_exclude_json, expose, source, metadata_json
            FROM mcp_servers
            WHERE id = ?
            "#,
        )
        .bind(id)
        .fetch_one(pool)
        .await?;
        let mut server = row_to_mcp_server(row);
        server.allowed_agent_kinds = load_allowed_agent_kinds(pool, &server.id).await?;
        Ok(server)
    }

    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        let mut transaction = pool.begin().await?;
        sqlx::query("DELETE FROM mcp_server_agent_assignments WHERE server_id = ?")
            .bind(&self.id)
            .execute(&mut *transaction)
            .await?;
        sqlx::query("DELETE FROM mcp_servers WHERE id = ?")
            .bind(&self.id)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(())
    }
}

pub fn row_to_mcp_server(row: sqlx::sqlite::SqliteRow) -> McpServerData {
    McpServerData {
        id: row.get("id"),
        name: row.get("name"),
        enabled: row
            .try_get::<i64, _>("enabled")
            .map(|value| value != 0)
            .unwrap_or(true),
        transport: McpServerTransport::from_str(
            &row.try_get::<String, _>("transport")
                .unwrap_or_else(|_| "stdio".to_string()),
        ),
        command: optional_string(&row, "command"),
        args: json_string_vec(&row, "args_json"),
        cwd: optional_string(&row, "cwd"),
        env: json_value(&row, "env_json", Value::Object(Default::default())),
        url: optional_string(&row, "url"),
        headers: json_value(&row, "headers_json", Value::Object(Default::default())),
        auth: optional_string(&row, "auth"),
        timeout_ms: row
            .try_get::<Option<i64>, _>("timeout_ms")
            .ok()
            .flatten()
            .and_then(|value| u64::try_from(value).ok()),
        connect_timeout_ms: row
            .try_get::<Option<i64>, _>("connect_timeout_ms")
            .ok()
            .flatten()
            .and_then(|value| u64::try_from(value).ok()),
        tools_include: json_string_vec(&row, "tools_include_json"),
        tools_exclude: json_string_vec(&row, "tools_exclude_json"),
        expose: McpToolExposeMode::from_str(
            &row.try_get::<String, _>("expose")
                .unwrap_or_else(|_| "direct".to_string()),
        ),
        source: row.try_get("source").unwrap_or_else(|_| "user".to_string()),
        metadata: json_value(&row, "metadata_json", Value::Object(Default::default())),
        allowed_agent_kinds: BTreeSet::new(),
    }
}

pub(crate) async fn load_allowed_agent_kinds(
    pool: &SqlitePool,
    server_id: &str,
) -> sqlx::Result<BTreeSet<AgentKind>> {
    let values = sqlx::query_scalar::<_, String>(
        "SELECT agent_kind FROM mcp_server_agent_assignments WHERE server_id = ?",
    )
    .bind(server_id)
    .fetch_all(pool)
    .await?;
    Ok(values
        .into_iter()
        .filter_map(|value| AgentKind::from_str(&value).ok())
        .collect())
}

fn optional_string(row: &sqlx::sqlite::SqliteRow, column: &str) -> Option<String> {
    row.try_get::<Option<String>, _>(column)
        .ok()
        .flatten()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn json_string_vec(row: &sqlx::sqlite::SqliteRow, column: &str) -> Vec<String> {
    row.try_get::<String, _>(column)
        .ok()
        .and_then(|text| serde_json::from_str::<Vec<String>>(&text).ok())
        .unwrap_or_default()
}

fn json_value(row: &sqlx::sqlite::SqliteRow, column: &str, fallback: Value) -> Value {
    row.try_get::<String, _>(column)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or(fallback)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::crud::open_sqlite_pool;

    fn sample_server(id: &str, allowed_agent_kinds: BTreeSet<AgentKind>) -> McpServerData {
        McpServerData {
            id: id.to_string(),
            name: format!("server-{id}"),
            enabled: true,
            transport: McpServerTransport::Stdio,
            command: Some("test-mcp".to_string()),
            args: Vec::new(),
            cwd: None,
            env: serde_json::json!({}),
            url: None,
            headers: serde_json::json!({}),
            auth: None,
            timeout_ms: None,
            connect_timeout_ms: None,
            tools_include: Vec::new(),
            tools_exclude: Vec::new(),
            expose: McpToolExposeMode::Direct,
            source: "test".to_string(),
            metadata: serde_json::json!({}),
            allowed_agent_kinds,
        }
    }

    #[tokio::test]
    async fn existing_servers_without_assignments_default_to_main_and_sub() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&tmp.path().join("data.sqlite"))
            .await
            .unwrap();
        McpServerData::create_schema(&pool).await.unwrap();
        sqlx::query("INSERT INTO mcp_servers (id, name) VALUES ('legacy', 'legacy')")
            .execute(&pool)
            .await
            .unwrap();

        McpServerData::create_schema(&pool).await.unwrap();

        let server = McpServerData::find_by_id(&pool, "legacy").await.unwrap();
        assert_eq!(
            server.allowed_agent_kinds,
            BTreeSet::from([AgentKind::Main, AgentKind::Sub])
        );
    }

    #[tokio::test]
    async fn assignments_round_trip_replace_and_delete_consistently() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&tmp.path().join("data.sqlite"))
            .await
            .unwrap();
        McpServerData::create_schema(&pool).await.unwrap();
        let all_kinds = BTreeSet::from([AgentKind::Main, AgentKind::Sub, AgentKind::Recovery]);
        let mut server = sample_server("round-trip", all_kinds.clone());
        server.upsert(&pool).await.unwrap();

        let by_id = McpServerData::find_by_id(&pool, "round-trip")
            .await
            .unwrap();
        let by_name = McpServerData::get_mcp_server_by_name(&pool, "server-round-trip")
            .await
            .unwrap()
            .unwrap();
        let from_all = McpServerData::all(&pool).await.unwrap().remove(0);
        assert_eq!(by_id.allowed_agent_kinds, all_kinds);
        assert_eq!(by_name.allowed_agent_kinds, all_kinds);
        assert_eq!(from_all.allowed_agent_kinds, all_kinds);

        server.allowed_agent_kinds = BTreeSet::from([AgentKind::Recovery]);
        server.upsert(&pool).await.unwrap();
        let updated = McpServerData::find_by_id(&pool, "round-trip")
            .await
            .unwrap();
        assert_eq!(
            updated.allowed_agent_kinds,
            BTreeSet::from([AgentKind::Recovery])
        );

        server.delete(&pool).await.unwrap();
        let assignment_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM mcp_server_agent_assignments WHERE server_id = ?",
        )
        .bind("round-trip")
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(assignment_count, 0);
    }
}
