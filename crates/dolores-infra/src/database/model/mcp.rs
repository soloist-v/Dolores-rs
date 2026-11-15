use std::borrow::Borrow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;
use std::path::{Component, Path, PathBuf};

use crate::database::model::{AgentKind, Table};
use crate::utils::AsPosixPath;
use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Encode, Row, Sqlite, SqlitePool, Type};
use strum::{AsRefStr, EnumString};
use uuid::Uuid;

pub const MCP_SERVER_MANIFEST_FILE: &str = "manifest.json";
pub const CURRENT_MCP_SERVER_MANIFEST_VERSION: u32 = 1;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct McpServerManifest {
    #[serde(default = "default_manifest_version")]
    pub manifest_version: u32,
    pub id: String,
    #[serde(default = "default_server_version")]
    pub version: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub server: McpServerSpec,
}

impl McpServerManifest {
    pub fn new(
        id: String,
        name: String,
        description: String,
        tags: Vec<String>,
        server: McpServerSpec,
    ) -> Self {
        Self {
            manifest_version: CURRENT_MCP_SERVER_MANIFEST_VERSION,
            id,
            version: default_server_version(),
            name,
            description,
            tags,
            icon: None,
            server,
        }
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        validate_server_id(&self.id)?;
        if self.manifest_version != CURRENT_MCP_SERVER_MANIFEST_VERSION {
            bail!(
                "unsupported MCP server manifest version {} for {} (expected {})",
                self.manifest_version,
                self.id,
                CURRENT_MCP_SERVER_MANIFEST_VERSION
            );
        }
        if self.version.trim().is_empty() {
            bail!("MCP server {} version must not be empty", self.id);
        }
        if self.name.trim().is_empty() {
            bail!("MCP server {} name must not be empty", self.id);
        }
        if let Some(icon) = self.icon.as_deref() {
            validate_asset_path(icon)?;
        }
        self.server.validate(&self.id)
    }

    pub fn resolve_icon_path(&self, home_dir: &Path) -> anyhow::Result<Option<PathBuf>> {
        let Some(icon) = self.icon.as_deref() else {
            return Ok(None);
        };
        validate_asset_path(icon)?;
        Ok(Some(home_dir.join(icon)))
    }

    pub async fn load(home_dir: &Path) -> anyhow::Result<Self> {
        let path = home_dir.join(MCP_SERVER_MANIFEST_FILE);
        let metadata = tokio::fs::symlink_metadata(&path)
            .await
            .with_context(|| format!("failed to inspect MCP manifest {}", path.display()))?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            bail!("MCP manifest is not a regular file: {}", path.display());
        }
        let bytes = tokio::fs::read(&path)
            .await
            .with_context(|| format!("failed to read MCP manifest {}", path.display()))?;
        let manifest: Self = serde_json::from_slice(&bytes)
            .with_context(|| format!("invalid MCP manifest JSON: {}", path.display()))?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub async fn write(&self, home_dir: &Path) -> anyhow::Result<()> {
        self.validate()?;
        tokio::fs::create_dir_all(home_dir).await?;
        let path = home_dir.join(MCP_SERVER_MANIFEST_FILE);
        let temp_path = home_dir.join(format!(".{MCP_SERVER_MANIFEST_FILE}.{}", Uuid::now_v7()));
        let bytes = serde_json::to_vec_pretty(self)?;
        if let Err(error) = tokio::fs::write(&temp_path, bytes).await {
            let _ = tokio::fs::remove_file(&temp_path).await;
            return Err(error).with_context(|| {
                format!(
                    "failed to write temporary MCP manifest {}",
                    temp_path.display()
                )
            });
        }
        #[cfg(windows)]
        if tokio::fs::try_exists(&path).await.unwrap_or(false) {
            tokio::fs::remove_file(&path)
                .await
                .with_context(|| format!("failed to replace MCP manifest {}", path.display()))?;
        }
        if let Err(error) = tokio::fs::rename(&temp_path, &path).await {
            let _ = tokio::fs::remove_file(&temp_path).await;
            return Err(error)
                .with_context(|| format!("failed to install MCP manifest {}", path.display()));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(tag = "type", content = "config", rename_all = "snake_case")]
pub enum McpServerSpec {
    Stdio(StdioMcpCfg),
    StreamableHttp(StreamableHttpMcpCfg),
    Sse(SseMcpCfg),
    Command(CommandServerCfg),
}

impl McpServerSpec {
    fn validate(&self, id: &str) -> anyhow::Result<()> {
        match self {
            Self::Stdio(cfg) => {
                if cfg.program.trim().is_empty() {
                    bail!("stdio MCP server {id} program must not be empty");
                }
            }
            Self::StreamableHttp(cfg) | Self::Sse(cfg) => {
                let url = url::Url::parse(cfg.url.trim())
                    .with_context(|| format!("invalid HTTP MCP URL for {id}"))?;
                if !matches!(url.scheme(), "http" | "https") {
                    bail!("HTTP MCP server {id} requires an http or https URL");
                }
            }
            Self::Command(cfg) => cfg.validate(id)?,
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
pub struct StdioMcpCfg {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
pub struct StreamableHttpMcpCfg {
    pub url: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
}

/// Legacy HTTP+SSE uses the same URL, headers and credential configuration.
pub type SseMcpCfg = StreamableHttpMcpCfg;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
pub struct CommandServerCfg {
    pub program: String,
    #[serde(default)]
    pub base_args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default = "default_command_timeout_ms")]
    pub default_timeout_ms: u64,
    pub tools: Vec<CommandSubcommandCfg>,
}

impl CommandServerCfg {
    fn validate(&self, id: &str) -> anyhow::Result<()> {
        if self.program.trim().is_empty() {
            bail!("command MCP server {id} program must not be empty");
        }
        if self.default_timeout_ms == 0 {
            bail!("command MCP server {id} default timeout must be positive");
        }
        if self.tools.is_empty() {
            bail!("command MCP server {id} must declare at least one tool");
        }
        let mut names = BTreeSet::new();
        for tool in &self.tools {
            if tool.name.trim().is_empty() {
                bail!("command MCP server {id} contains an empty tool name");
            }
            if !names.insert(tool.name.trim()) {
                bail!(
                    "command MCP server {id} contains duplicate tool {}",
                    tool.name
                );
            }
            if !tool.input_schema.is_object() {
                bail!(
                    "command MCP tool {} input_schema must be an object",
                    tool.name
                );
            }
            if tool.success_exit_codes.is_empty() {
                bail!(
                    "command MCP tool {} must declare a success exit code",
                    tool.name
                );
            }
            if tool.timeout_ms == Some(0) {
                bail!("command MCP tool {} timeout must be positive", tool.name);
            }
            for token in &tool.command_path {
                if token.trim().is_empty() || token.contains("${") {
                    bail!(
                        "command MCP tool {} command_path must contain static tokens",
                        tool.name
                    );
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
pub struct CommandSubcommandCfg {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub readonly: bool,
    #[serde(default)]
    pub command_path: Vec<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default = "empty_object_schema")]
    pub input_schema: Value,
    #[serde(default)]
    pub input: CommandInputAdapterCfg,
    #[serde(default)]
    pub output: OutputAdapterCfg,
    #[serde(default = "default_success_exit_codes")]
    pub success_exit_codes: BTreeSet<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CommandInputAdapterCfg {
    #[default]
    Arguments,
    JsonStdin,
}

#[derive(
    Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq, AsRefStr, EnumString,
    schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum OutputAdapterCfg {
    #[default]
    Raw,
    Json,
    JsonLines,
}

#[derive(
    Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq, AsRefStr, EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum McpServerSource {
    #[default]
    User,
    Imported,
    Bundled,
    Marketplace,
}

impl McpServerSource {
    pub fn as_str(&self) -> &str {
        self.as_ref()
    }

    fn from_database(value: &str) -> anyhow::Result<Self> {
        value
            .parse()
            .with_context(|| format!("unsupported MCP server source: {value}"))
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq, schemars::JsonSchema)]
pub struct McpClientPolicy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect_timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct McpServerRegistration {
    pub id: String,
    pub home_dir: String,
    pub enabled: bool,
    pub allowed_agent_kinds: BTreeSet<AgentKind>,
    #[serde(default)]
    pub tools_include: Vec<String>,
    #[serde(default)]
    pub tools_exclude: Vec<String>,
    #[serde(default)]
    pub source: McpServerSource,
    #[serde(default)]
    pub client: McpClientPolicy,
}

impl McpServerRegistration {
    pub fn new_unpersisted(id: String) -> Self {
        Self {
            home_dir: format!("${{mcp_servers_dir}}/{id}"),
            id,
            enabled: true,
            allowed_agent_kinds: BTreeSet::from([AgentKind::Main, AgentKind::Sub]),
            tools_include: Vec::new(),
            tools_exclude: Vec::new(),
            source: McpServerSource::User,
            client: McpClientPolicy::default(),
        }
    }

    pub fn resolve_home_dir(
        &self,
        data_home: &Path,
        mcp_servers_dir: &Path,
    ) -> anyhow::Result<PathBuf> {
        let template = if self.home_dir.trim().is_empty() {
            format!("${{mcp_servers_dir}}/{}", self.id)
        } else {
            self.home_dir.clone()
        };
        let rendered = template
            .replace("${mcp_servers_dir}", &mcp_servers_dir.as_posix_path())
            .replace("${data_home}", &data_home.as_posix_path());
        if rendered.contains("${") {
            bail!(
                "MCP server {} home directory contains an unsupported placeholder: {}",
                self.id,
                rendered
            );
        }
        let path = PathBuf::from(rendered);
        let path = if path.is_absolute() {
            path
        } else {
            data_home.join(path)
        };
        let root = normalize_lexically(mcp_servers_dir);
        let home = normalize_lexically(&path);
        if home == root || !home.starts_with(&root) {
            bail!(
                "MCP server {} home directory is outside MCP servers root: {}",
                self.id,
                path.display()
            );
        }
        Ok(home)
    }

    pub async fn all(pool: &SqlitePool) -> anyhow::Result<Vec<Self>> {
        let rows = sqlx::query(
            "SELECT id, home_dir, enabled, allowed_agent_kinds_json, tools_include_json, \
             tools_exclude_json, source, client_policy_json FROM mcp_servers ORDER BY id",
        )
        .fetch_all(pool)
        .await?;
        rows.into_iter().map(row_to_registration).collect()
    }

    pub async fn query(
        pool: &SqlitePool,
        limit: usize,
        offset: usize,
    ) -> anyhow::Result<Vec<Self>> {
        let rows = sqlx::query(
            "SELECT id, home_dir, enabled, allowed_agent_kinds_json, tools_include_json, \
             tools_exclude_json, source, client_policy_json FROM mcp_servers \
             ORDER BY id LIMIT ? OFFSET ?",
        )
        .bind(limit as i64)
        .bind(offset as i64)
        .fetch_all(pool)
        .await?;
        rows.into_iter().map(row_to_registration).collect()
    }

    pub async fn insert(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        validate_server_id(&self.id)?;
        sqlx::query(
            "INSERT INTO mcp_servers \
             (id, home_dir, enabled, allowed_agent_kinds_json, tools_include_json, \
              tools_exclude_json, source, client_policy_json) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&self.id)
        .bind(self.persisted_home_dir())
        .bind(self.enabled)
        .bind(serde_json::to_string(&self.allowed_agent_kinds)?)
        .bind(serde_json::to_string(&self.tools_include)?)
        .bind(serde_json::to_string(&self.tools_exclude)?)
        .bind(self.source.as_str())
        .bind(serde_json::to_string(&self.client)?)
        .execute(pool)
        .await?;
        Ok(())
    }

    fn persisted_home_dir(&self) -> String {
        if self.home_dir.trim().is_empty() {
            format!("${{mcp_servers_dir}}/{}", self.id)
        } else {
            self.home_dir.clone()
        }
    }
}

impl Table for McpServerRegistration {
    type PrimaryKey = String;

    fn table_name() -> &'static str {
        "mcp_servers"
    }

    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        let columns = sqlx::query("PRAGMA table_info(mcp_servers)")
            .fetch_all(pool)
            .await?;
        let column_names = columns
            .iter()
            .map(|row| row.try_get::<String, _>("name"))
            .collect::<Result<Vec<_>, _>>()?;
        let expected_columns = [
            "id",
            "home_dir",
            "enabled",
            "allowed_agent_kinds_json",
            "tools_include_json",
            "tools_exclude_json",
            "source",
            "client_policy_json",
        ];
        if !column_names.is_empty() && column_names.iter().map(String::as_str).ne(expected_columns)
        {
            sqlx::query("DROP TABLE mcp_servers").execute(pool).await?;
        }
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS mcp_servers (
                id TEXT PRIMARY KEY,
                home_dir TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,
                allowed_agent_kinds_json TEXT NOT NULL DEFAULT '["main","sub"]',
                tools_include_json TEXT NOT NULL DEFAULT '[]',
                tools_exclude_json TEXT NOT NULL DEFAULT '[]',
                source TEXT NOT NULL DEFAULT 'user',
                client_policy_json TEXT NOT NULL DEFAULT '{}'
            );
            "#,
        )
        .execute(pool)
        .await?;
        sqlx::query("CREATE TABLE IF NOT EXISTS mcp_verifications(server_id TEXT PRIMARY KEY REFERENCES mcp_servers(id) ON DELETE CASCADE,revision TEXT NOT NULL,evidence_json TEXT NOT NULL CHECK(json_valid(evidence_json)),verified_at TEXT NOT NULL)").execute(pool).await?;
        Ok(())
    }

    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
        validate_server_id(&self.id)?;
        sqlx::query(
            r#"
            INSERT INTO mcp_servers
                (id, home_dir, enabled, allowed_agent_kinds_json, tools_include_json,
                 tools_exclude_json, source, client_policy_json)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                home_dir = excluded.home_dir,
                enabled = excluded.enabled,
                allowed_agent_kinds_json = excluded.allowed_agent_kinds_json,
                tools_include_json = excluded.tools_include_json,
                tools_exclude_json = excluded.tools_exclude_json,
                source = excluded.source,
                client_policy_json = excluded.client_policy_json
            "#,
        )
        .bind(&self.id)
        .bind(self.persisted_home_dir())
        .bind(self.enabled)
        .bind(serde_json::to_string(&self.allowed_agent_kinds)?)
        .bind(serde_json::to_string(&self.tools_include)?)
        .bind(serde_json::to_string(&self.tools_exclude)?)
        .bind(self.source.as_str())
        .bind(serde_json::to_string(&self.client)?)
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
            "SELECT id, home_dir, enabled, allowed_agent_kinds_json, tools_include_json, \
             tools_exclude_json, source, client_policy_json FROM mcp_servers WHERE id = ?",
        )
        .bind(id)
        .fetch_one(pool)
        .await?;
        row_to_registration(row)
    }

    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM mcp_servers WHERE id = ?")
            .bind(&self.id)
            .execute(pool)
            .await?;
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct InstalledMcpServer {
    pub manifest: McpServerManifest,
    pub registration: McpServerRegistration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpServerCredential {
    pub id: String,
    pub bearer_token: String,
}

impl McpServerCredential {
    pub async fn find(pool: &SqlitePool, id: &str) -> anyhow::Result<Option<Self>> {
        let row = sqlx::query("SELECT id, bearer_token FROM mcp_credentials WHERE id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await?;
        row.map(|row| {
            Ok(Self {
                id: row.try_get("id")?,
                bearer_token: row.try_get("bearer_token")?,
            })
        })
        .transpose()
    }

    pub async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        if self.id.trim().is_empty() {
            bail!("MCP credential id must not be empty");
        }
        sqlx::query(
            "INSERT INTO mcp_credentials (id, bearer_token) VALUES (?, ?) \
             ON CONFLICT(id) DO UPDATE SET bearer_token = excluded.bearer_token",
        )
        .bind(&self.id)
        .bind(&self.bearer_token)
        .execute(pool)
        .await?;
        Ok(())
    }

    pub async fn delete(pool: &SqlitePool, id: &str) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM mcp_credentials WHERE id = ?")
            .bind(id)
            .execute(pool)
            .await?;
        Ok(())
    }
}

fn row_to_registration(row: sqlx::sqlite::SqliteRow) -> anyhow::Result<McpServerRegistration> {
    let id: String = row.try_get("id")?;
    Ok(McpServerRegistration {
        home_dir: row.try_get("home_dir")?,
        enabled: row.try_get::<i64, _>("enabled")? != 0,
        allowed_agent_kinds: parse_json_column(&row, "allowed_agent_kinds_json", &id)?,
        tools_include: parse_json_column(&row, "tools_include_json", &id)?,
        tools_exclude: parse_json_column(&row, "tools_exclude_json", &id)?,
        source: McpServerSource::from_database(&row.try_get::<String, _>("source")?)?,
        client: parse_json_column(&row, "client_policy_json", &id)?,
        id,
    })
}

fn parse_json_column<T: for<'de> Deserialize<'de>>(
    row: &sqlx::sqlite::SqliteRow,
    column: &str,
    id: &str,
) -> anyhow::Result<T> {
    let value: String = row.try_get(column)?;
    serde_json::from_str(&value)
        .with_context(|| format!("invalid {column} JSON for MCP server {id}"))
}

pub(crate) fn validate_server_id(id: &str) -> anyhow::Result<()> {
    let mut components = Path::new(id).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(component)), None) if component == std::ffi::OsStr::new(id) => {
            Ok(())
        }
        _ => bail!("MCP server id must be a non-empty path-safe name: {id:?}"),
    }
}

fn validate_asset_path(path: &str) -> anyhow::Result<()> {
    let path = Path::new(path);
    if path.as_os_str().is_empty()
        || path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::Prefix(_) | Component::RootDir | Component::ParentDir
            )
        })
    {
        bail!("MCP icon path must be relative and remain inside the server home");
    }
    Ok(())
}

fn normalize_lexically(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    normalized.push(Component::ParentDir.as_os_str());
                }
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

fn default_manifest_version() -> u32 {
    CURRENT_MCP_SERVER_MANIFEST_VERSION
}

fn default_server_version() -> String {
    "0.1.0".to_string()
}

fn default_command_timeout_ms() -> u64 {
    30_000
}

fn default_success_exit_codes() -> BTreeSet<i32> {
    BTreeSet::from([0])
}

fn empty_object_schema() -> Value {
    serde_json::json!({"type": "object", "properties": {}})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_manifest(id: &str) -> McpServerManifest {
        McpServerManifest::new(
            id.to_string(),
            "sample".into(),
            "sample MCP server".into(),
            vec!["test".into()],
            McpServerSpec::Stdio(StdioMcpCfg {
                program: "sample-server".into(),
                args: Vec::new(),
                cwd: None,
                env: BTreeMap::new(),
            }),
        )
    }

    #[tokio::test]
    async fn registration_round_trip_only_persists_local_policy() {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        McpServerRegistration::create_schema(&pool).await.unwrap();
        let mut registration = McpServerRegistration::new_unpersisted("sample".into());
        registration.allowed_agent_kinds = BTreeSet::from([AgentKind::Recovery]);
        registration.client.request_timeout_ms = Some(12_345);
        registration.upsert(&pool).await.unwrap();
        let loaded = McpServerRegistration::find_by_id(&pool, "sample")
            .await
            .unwrap();
        assert_eq!(loaded, registration);

        let columns = sqlx::query("PRAGMA table_info(mcp_servers)")
            .fetch_all(&pool)
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.try_get::<String, _>("name").unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            columns,
            vec![
                "id",
                "home_dir",
                "enabled",
                "allowed_agent_kinds_json",
                "tools_include_json",
                "tools_exclude_json",
                "source",
                "client_policy_json"
            ]
        );
    }

    #[tokio::test]
    async fn incompatible_registration_schema_is_replaced_without_migration() {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::query(
            "CREATE TABLE mcp_servers (id TEXT PRIMARY KEY, name TEXT NOT NULL, enabled INTEGER)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO mcp_servers (id, name, enabled) VALUES ('legacy', 'old', 1)")
            .execute(&pool)
            .await
            .unwrap();

        McpServerRegistration::create_schema(&pool).await.unwrap();

        assert!(McpServerRegistration::all(&pool).await.unwrap().is_empty());
        let columns = sqlx::query("PRAGMA table_info(mcp_servers)")
            .fetch_all(&pool)
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.try_get::<String, _>("name").unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            columns,
            vec![
                "id",
                "home_dir",
                "enabled",
                "allowed_agent_kinds_json",
                "tools_include_json",
                "tools_exclude_json",
                "source",
                "client_policy_json"
            ]
        );
    }

    #[tokio::test]
    async fn manifest_round_trip_uses_package_root() {
        let temp = tempfile::tempdir().unwrap();
        let manifest = sample_manifest("sample");
        manifest.write(temp.path()).await.unwrap();
        assert_eq!(
            McpServerManifest::load(temp.path()).await.unwrap(),
            manifest
        );
    }

    #[tokio::test]
    async fn legacy_sse_manifest_round_trip_preserves_remote_config() {
        let temp = tempfile::tempdir().unwrap();
        let mut manifest = sample_manifest("legacy");
        manifest.server = McpServerSpec::Sse(SseMcpCfg {
            url: "https://example.com/sse".into(),
            headers: BTreeMap::from([("X-Api-Key".into(), "${home_dir}".into())]),
            credential: Some("legacy".into()),
        });
        manifest.write(temp.path()).await.unwrap();
        let loaded = McpServerManifest::load(temp.path()).await.unwrap();
        assert_eq!(loaded, manifest);
        assert_eq!(
            serde_json::to_value(loaded).unwrap()["server"]["type"],
            "sse"
        );
        if let McpServerSpec::Sse(cfg) = &mut manifest.server {
            cfg.url = "file:///tmp/events".into();
        }
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn command_manifest_rejects_duplicate_tools() {
        let tool = CommandSubcommandCfg {
            name: "search".into(),
            description: "search".into(),
            readonly: true,
            command_path: Vec::new(),
            args: Vec::new(),
            input_schema: empty_object_schema(),
            input: CommandInputAdapterCfg::Arguments,
            output: OutputAdapterCfg::Json,
            success_exit_codes: BTreeSet::from([0]),
            timeout_ms: None,
        };
        let mut manifest = sample_manifest("commands");
        manifest.server = McpServerSpec::Command(CommandServerCfg {
            program: "rg".into(),
            base_args: Vec::new(),
            cwd: None,
            env: BTreeMap::new(),
            default_timeout_ms: 1_000,
            tools: vec![tool.clone(), tool],
        });
        assert!(manifest.validate().is_err());
    }
}
