use std::borrow::Borrow;
use std::collections::BTreeSet;
use std::fmt::Display;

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
        Ok(())
    }

    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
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
        Ok(row_to_mcp_server(row))
    }

    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM mcp_servers WHERE id = ?")
            .bind(&self.id)
            .execute(pool)
            .await?;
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
    }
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
