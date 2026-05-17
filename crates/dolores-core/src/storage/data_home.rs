use crate::config::InlineModelConfig;
use crate::storage::{ChatItemRecord, RunLog, SessionSummary, ToolCallRecord};
use crate::utils::paths::current_exe_dir;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct ProviderRecord {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub key: String,
}

#[derive(Debug, Clone)]
pub struct ModelRecord {
    pub id: String,
    pub provider_id: String,
    pub name: String,
    pub api_model: String,
    pub max_retries: usize,
    pub max_context_tokens: usize,
    pub max_completion_tokens: usize,
    pub parallel_tool_calls: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct ResolvedModelConfig {
    pub id: Option<String>,
    pub base_url: String,
    pub key: String,
    pub api_model: String,
    pub max_retries: usize,
    pub max_context_tokens: usize,
    pub max_completion_tokens: usize,
    pub parallel_tool_calls: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceKind {
    Managed,
    External,
}

impl WorkspaceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Managed => "managed",
            Self::External => "external",
        }
    }

    pub fn from_workspace_option(workspace: Option<&Path>) -> Self {
        if workspace.is_some() {
            Self::External
        } else {
            Self::Managed
        }
    }
}

#[derive(Debug, Clone)]
pub struct DataHome {
    root: PathBuf,
    pool: SqlitePool,
}

impl PartialEq for DataHome {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root
    }
}

#[derive(Debug, Clone)]
pub struct RuntimeSessionPaths {
    pub session_id: String,
    pub workspace: PathBuf,
    pub workspace_kind: WorkspaceKind,
    pub session_dir: PathBuf,
    pub private_dir: PathBuf,
    pub process_dir: PathBuf,
}

impl DataHome {
    pub async fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let root = path.into();
        tokio::fs::create_dir_all(root.join("sessions")).await?;
        tokio::fs::create_dir_all(root.join("workspaces")).await?;
        let sqlite_path = root.join("data.sqlite");
        let pool = open_sqlite_pool(&sqlite_path).await?;
        create_home_schema(&pool).await?;
        Ok(Self { root, pool })
    }

    pub async fn open_default() -> Result<Self> {
        Self::open(default_data_home()?).await
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn sqlite_path(&self) -> PathBuf {
        self.root.join("data.sqlite")
    }

    pub async fn open_session_log(&self, session_id: &str) -> Result<RunLog> {
        let session = self.get_session(session_id).await?;
        let session_dir = session
            .map(|session| {
                if session.session_dir.trim().is_empty() {
                    self.root.join("sessions").join(session_id)
                } else {
                    PathBuf::from(session.session_dir)
                }
            })
            .unwrap_or_else(|| self.root.join("sessions").join(session_id));
        RunLog::init(&session_dir.join("session.sqlite")).await
    }

    pub async fn list_sessions(&self) -> Result<Vec<SessionSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT id, name, workspace_path, workspace_kind, session_dir, created_at, updated_at,
                   started_at, ended_at, status, initial_user_text, last_message_preview,
                   metadata_json
            FROM sessions
            ORDER BY updated_at DESC, created_at DESC
            "#,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(session_summary_from_row).collect())
    }

    pub async fn load_chat_timeline(
        &self,
        session_id: &str,
        after_seq: Option<i64>,
        limit: i64,
    ) -> Result<Vec<ChatItemRecord>> {
        self.open_session_log(session_id)
            .await?
            .load_chat_timeline(session_id, after_seq, limit)
            .await
    }

    pub async fn load_tool_call(
        &self,
        session_id: &str,
        tool_call_id: i64,
    ) -> Result<Option<ToolCallRecord>> {
        self.open_session_log(session_id)
            .await?
            .load_tool_call(tool_call_id)
            .await
    }

    pub async fn prepare_runtime_session(
        &self,
        session_id: Option<&str>,
        session_name: Option<&str>,
        workspace: Option<PathBuf>,
    ) -> Result<RuntimeSessionPaths> {
        if let Some(session_id) = session_id
            && let Some(existing) = self.get_session(session_id).await?
            && !existing.workspace_path.trim().is_empty()
        {
            return self.paths_from_existing(existing).await;
        }

        let session_id = session_id
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| Uuid::new_v4().simple().to_string());
        let workspace_kind = WorkspaceKind::from_workspace_option(workspace.as_deref());
        let workspace = match workspace {
            Some(path) => path,
            None => self.root.join("workspaces").join(&session_id),
        };
        tokio::fs::create_dir_all(&workspace).await?;
        let workspace = normalize_windows_verbatim_path(tokio::fs::canonicalize(&workspace).await?);
        let session_dir = self.root.join("sessions").join(&session_id);
        let private_dir = session_dir.join("private");
        let process_dir = session_dir.join("processes");
        tokio::fs::create_dir_all(&private_dir).await?;
        tokio::fs::create_dir_all(&process_dir).await?;
        let session_dir =
            normalize_windows_verbatim_path(tokio::fs::canonicalize(&session_dir).await?);
        let private_dir =
            normalize_windows_verbatim_path(tokio::fs::canonicalize(&private_dir).await?);
        let process_dir =
            normalize_windows_verbatim_path(tokio::fs::canonicalize(&process_dir).await?);
        let name = session_name
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or("New session");
        self.upsert_session_metadata(SessionMetadata {
            id: session_id.clone(),
            name: name.to_string(),
            workspace_path: path_string(&workspace),
            workspace_kind: workspace_kind.as_str().to_string(),
            session_dir: path_string(&session_dir),
            status: "ready".to_string(),
            metadata_json: "{}".to_string(),
        })
        .await?;
        Ok(RuntimeSessionPaths {
            session_id,
            workspace,
            workspace_kind,
            session_dir,
            private_dir,
            process_dir,
        })
    }

    pub async fn list_providers(&self) -> Result<Vec<ProviderRecord>> {
        let rows = sqlx::query("SELECT id, name, base_url, key FROM providers ORDER BY name, id")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows
            .into_iter()
            .map(|row| ProviderRecord {
                id: row.get("id"),
                name: row.try_get("name").unwrap_or_default(),
                base_url: row.try_get("base_url").unwrap_or_default(),
                key: row.try_get("key").unwrap_or_default(),
            })
            .collect())
    }

    pub async fn list_models(&self, provider_id: Option<&str>) -> Result<Vec<ModelRecord>> {
        let (sql, provider) = if let Some(provider_id) = provider_id {
            (
                r#"
                SELECT id, provider_id, name, api_model, max_retries, max_context_tokens,
                       max_completion_tokens, parallel_tool_calls
                FROM models
                WHERE provider_id = ?
                ORDER BY name, api_model
                "#,
                Some(provider_id),
            )
        } else {
            (
                r#"
                SELECT id, provider_id, name, api_model, max_retries, max_context_tokens,
                       max_completion_tokens, parallel_tool_calls
                FROM models
                ORDER BY name, api_model
                "#,
                None,
            )
        };
        let mut query = sqlx::query(sql);
        if let Some(provider_id) = provider {
            query = query.bind(provider_id);
        }
        let rows = query.fetch_all(&self.pool).await?;
        Ok(rows.into_iter().map(model_from_row).collect())
    }

    pub async fn upsert_model(&self, model: ModelRecord) -> Result<()> {
        let now: DateTime<Utc> = Utc::now();
        sqlx::query(
            r#"
            INSERT INTO models
                (id, provider_id, name, api_model, max_retries, max_context_tokens,
                 max_completion_tokens, parallel_tool_calls, created_at, updated_at)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                provider_id = excluded.provider_id,
                name = excluded.name,
                api_model = excluded.api_model,
                max_retries = excluded.max_retries,
                max_context_tokens = excluded.max_context_tokens,
                max_completion_tokens = excluded.max_completion_tokens,
                parallel_tool_calls = excluded.parallel_tool_calls,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(model.id)
        .bind(model.provider_id)
        .bind(model.name)
        .bind(model.api_model)
        .bind(model.max_retries as i64)
        .bind(model.max_context_tokens as i64)
        .bind(model.max_completion_tokens as i64)
        .bind(
            model
                .parallel_tool_calls
                .map(|value| if value { 1_i64 } else { 0_i64 }),
        )
        .bind(now.to_rfc3339())
        .bind(now.to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn delete_model(&self, model_id: &str) -> Result<()> {
        sqlx::query(
            r#"
            UPDATE sessions
            SET current_model_id = ''
            WHERE current_model_id = ?
            "#,
        )
        .bind(model_id)
        .execute(&self.pool)
        .await?;
        sqlx::query("DELETE FROM models WHERE id = ?")
            .bind(model_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn upsert_inline_model(&self, model: &InlineModelConfig) -> Result<String> {
        let provider_id = stable_uuid(&format!("provider:{}:{}", model.base_url, model.key));
        let model_id = stable_uuid(&format!(
            "model:{}:{}:{}",
            model.base_url, model.key, model.model_id
        ));
        self.upsert_provider(ProviderRecord {
            id: provider_id.clone(),
            name: model.base_url.clone(),
            base_url: model.base_url.clone(),
            key: model.key.clone(),
        })
        .await?;
        self.upsert_model(ModelRecord {
            id: model_id.clone(),
            provider_id,
            name: model.model_id.clone(),
            api_model: model.model_id.clone(),
            max_retries: model.max_retries,
            max_context_tokens: model.max_context_tokens,
            max_completion_tokens: model.max_completion_tokens,
            parallel_tool_calls: model.parallel_tool_calls,
        })
        .await?;
        Ok(model_id)
    }

    pub async fn resolve_inline_model(
        &self,
        model: &InlineModelConfig,
    ) -> Result<ResolvedModelConfig> {
        Ok(ResolvedModelConfig {
            id: None,
            base_url: model.base_url.clone(),
            key: model.key.clone(),
            api_model: model.model_id.clone(),
            max_retries: model.max_retries,
            max_context_tokens: model.max_context_tokens,
            max_completion_tokens: model.max_completion_tokens,
            parallel_tool_calls: model.parallel_tool_calls,
        })
    }

    pub async fn list_models_for_provider(&self, provider_id: &str) -> Result<Vec<ModelRecord>> {
        let rows = sqlx::query(
            r#"
            SELECT id, provider_id, name, api_model, max_retries, max_context_tokens,
                   max_completion_tokens, parallel_tool_calls
            FROM models
            WHERE provider_id = ?
            ORDER BY name
            "#,
        )
        .bind(provider_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(model_from_row).collect())
    }

    pub async fn upsert_provider(&self, provider: ProviderRecord) -> Result<()> {
        let now: DateTime<Utc> = Utc::now();
        sqlx::query(
            r#"
            INSERT INTO providers (id, name, base_url, key, created_at, updated_at)
            VALUES (?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                base_url = excluded.base_url,
                key = excluded.key,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(provider.id)
        .bind(provider.name)
        .bind(provider.base_url)
        .bind(provider.key)
        .bind(now.to_rfc3339())
        .bind(now.to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn set_session_model(&self, session_id: &str, model_id: &str) -> Result<()> {
        let now: DateTime<Utc> = Utc::now();
        sqlx::query(
            r#"
            UPDATE sessions
            SET current_model_id = ?, updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(model_id)
        .bind(now.to_rfc3339())
        .bind(session_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn session_model_id(&self, session_id: &str) -> Result<Option<String>> {
        let row = sqlx::query("SELECT current_model_id FROM sessions WHERE id = ?")
            .bind(session_id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row
            .and_then(|row| row.try_get::<String, _>("current_model_id").ok())
            .filter(|id| !id.trim().is_empty()))
    }

    pub async fn resolve_model(&self, model_id: &str) -> Result<ResolvedModelConfig> {
        let row = sqlx::query(
            r#"
            SELECT m.id, p.base_url, p.key, m.api_model, m.max_retries,
                   m.max_context_tokens, m.max_completion_tokens, m.parallel_tool_calls
            FROM models m
            JOIN providers p ON p.id = m.provider_id
            WHERE m.id = ?
            "#,
        )
        .bind(model_id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| anyhow::anyhow!("model id not found: {model_id}"))?;
        Ok(ResolvedModelConfig {
            id: Some(row.get("id")),
            base_url: row.get("base_url"),
            key: row.get("key"),
            api_model: row.get("api_model"),
            max_retries: row.try_get::<i64, _>("max_retries").unwrap_or(0).max(0) as usize,
            max_context_tokens: row
                .try_get::<i64, _>("max_context_tokens")
                .unwrap_or(0)
                .max(0) as usize,
            max_completion_tokens: row
                .try_get::<i64, _>("max_completion_tokens")
                .unwrap_or(0)
                .max(0) as usize,
            parallel_tool_calls: row
                .try_get::<Option<i64>, _>("parallel_tool_calls")
                .ok()
                .flatten()
                .map(|value| value != 0),
        })
    }

    async fn paths_from_existing(&self, existing: SessionSummary) -> Result<RuntimeSessionPaths> {
        let workspace = PathBuf::from(&existing.workspace_path);
        tokio::fs::create_dir_all(&workspace).await?;
        let workspace = normalize_windows_verbatim_path(tokio::fs::canonicalize(&workspace).await?);
        let session_dir = if existing.session_dir.trim().is_empty() {
            self.root.join("sessions").join(&existing.id)
        } else {
            PathBuf::from(&existing.session_dir)
        };
        let private_dir = session_dir.join("private");
        let process_dir = session_dir.join("processes");
        tokio::fs::create_dir_all(&private_dir).await?;
        tokio::fs::create_dir_all(&process_dir).await?;
        let session_dir =
            normalize_windows_verbatim_path(tokio::fs::canonicalize(&session_dir).await?);
        let private_dir =
            normalize_windows_verbatim_path(tokio::fs::canonicalize(&private_dir).await?);
        let process_dir =
            normalize_windows_verbatim_path(tokio::fs::canonicalize(&process_dir).await?);
        let workspace_kind = if existing.workspace_kind == "external" {
            WorkspaceKind::External
        } else {
            WorkspaceKind::Managed
        };
        Ok(RuntimeSessionPaths {
            session_id: existing.id,
            workspace,
            workspace_kind,
            session_dir,
            private_dir,
            process_dir,
        })
    }

    pub async fn ping(&self) -> Result<()> {
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        Ok(())
    }

    pub async fn update_session_run_started(
        &self,
        session_id: &str,
        initial_user_text: &str,
        private_dir_id: &str,
        root_generation_id: i64,
    ) -> Result<()> {
        let now: DateTime<Utc> = Utc::now();
        sqlx::query(
            r#"
            UPDATE sessions
            SET started_at = ?,
                ended_at = NULL,
                updated_at = ?,
                status = 'running',
                initial_user_text = ?,
                last_message_preview = ?,
                metadata_json = json_set(COALESCE(NULLIF(metadata_json, ''), '{}'), '$.private_dir_id', ?, '$.root_generation_id', ?)
            WHERE id = ?
            "#,
        )
        .bind(now.to_rfc3339())
        .bind(now.to_rfc3339())
        .bind(initial_user_text)
        .bind(initial_user_text.chars().take(240).collect::<String>())
        .bind(private_dir_id)
        .bind(root_generation_id)
        .bind(session_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn update_session_status(&self, session_id: &str, status: &str) -> Result<()> {
        let now: DateTime<Utc> = Utc::now();
        sqlx::query("UPDATE sessions SET ended_at = ?, updated_at = ?, status = ? WHERE id = ?")
            .bind(now.to_rfc3339())
            .bind(now.to_rfc3339())
            .bind(status)
            .bind(session_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn update_session_preview(&self, session_id: &str, text: &str) -> Result<()> {
        let now: DateTime<Utc> = Utc::now();
        sqlx::query("UPDATE sessions SET last_message_preview = ?, updated_at = ? WHERE id = ?")
            .bind(text.chars().take(240).collect::<String>())
            .bind(now.to_rfc3339())
            .bind(session_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn get_session(&self, session_id: &str) -> Result<Option<SessionSummary>> {
        let row = sqlx::query(
            r#"
            SELECT id, name, workspace_path, workspace_kind, session_dir, created_at, updated_at,
                   started_at, ended_at, status, initial_user_text, last_message_preview,
                   metadata_json
            FROM sessions
            WHERE id = ?
            "#,
        )
        .bind(session_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(session_summary_from_row))
    }

    async fn upsert_session_metadata(&self, metadata: SessionMetadata) -> Result<()> {
        let now: DateTime<Utc> = Utc::now();
        sqlx::query(
            r#"
            INSERT INTO sessions
                (id, name, workspace_path, workspace_kind, session_dir, created_at, updated_at,
                 started_at, status, initial_user_text, last_message_preview, metadata_json)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, '', '', ?)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                workspace_path = excluded.workspace_path,
                workspace_kind = excluded.workspace_kind,
                session_dir = excluded.session_dir,
                updated_at = excluded.updated_at,
                status = excluded.status,
                metadata_json = excluded.metadata_json
            "#,
        )
        .bind(metadata.id)
        .bind(metadata.name)
        .bind(metadata.workspace_path)
        .bind(metadata.workspace_kind)
        .bind(metadata.session_dir)
        .bind(now.to_rfc3339())
        .bind(now.to_rfc3339())
        .bind(now.to_rfc3339())
        .bind(metadata.status)
        .bind(metadata.metadata_json)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct SessionMetadata {
    pub id: String,
    pub name: String,
    pub workspace_path: String,
    pub workspace_kind: String,
    pub session_dir: String,
    pub status: String,
    pub metadata_json: String,
}

pub fn default_data_home() -> Result<PathBuf> {
    Ok(current_exe_dir()?.join("data"))
}

pub fn resolve_data_home(launch_dir: &Path, value: Option<&Path>) -> Result<PathBuf> {
    let path = match value {
        Some(path) if path.is_absolute() => path.to_path_buf(),
        Some(path) => launch_dir.join(path),
        None => default_data_home()?,
    };
    Ok(path)
}

async fn open_sqlite_pool(path: &Path) -> Result<SqlitePool> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    Ok(SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true),
        )
        .await?)
}

async fn create_home_schema(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS sessions (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL DEFAULT '',
            workspace_path TEXT NOT NULL DEFAULT '',
            workspace_kind TEXT NOT NULL DEFAULT 'managed',
            session_dir TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL DEFAULT '',
            updated_at TEXT NOT NULL DEFAULT '',
            started_at TEXT NOT NULL DEFAULT '',
            ended_at TEXT,
            status TEXT NOT NULL,
            initial_user_text TEXT NOT NULL DEFAULT '',
            last_message_preview TEXT NOT NULL DEFAULT '',
            metadata_json TEXT NOT NULL DEFAULT '{}'
        );
        "#,
    )
    .execute(pool)
    .await?;
    ensure_column(
        pool,
        "sessions",
        "current_model_id",
        "TEXT NOT NULL DEFAULT ''",
    )
    .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_home_sessions_updated ON sessions(updated_at);")
        .execute(pool)
        .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_home_sessions_status ON sessions(status);")
        .execute(pool)
        .await?;
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS providers (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL DEFAULT '',
            base_url TEXT NOT NULL DEFAULT '',
            key TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL DEFAULT '',
            updated_at TEXT NOT NULL DEFAULT ''
        );
        "#,
    )
    .execute(pool)
    .await?;
    ensure_column(pool, "providers", "key", "TEXT NOT NULL DEFAULT ''").await?;
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS models (
            id TEXT PRIMARY KEY,
            provider_id TEXT NOT NULL,
            name TEXT NOT NULL DEFAULT '',
            api_model TEXT NOT NULL DEFAULT '',
            max_retries INTEGER NOT NULL DEFAULT 0,
            max_context_tokens INTEGER NOT NULL DEFAULT 0,
            max_completion_tokens INTEGER NOT NULL DEFAULT 0,
            parallel_tool_calls INTEGER,
            created_at TEXT NOT NULL DEFAULT '',
            updated_at TEXT NOT NULL DEFAULT '',
            FOREIGN KEY(provider_id) REFERENCES providers(id) ON DELETE CASCADE
        );
        "#,
    )
    .execute(pool)
    .await?;
    Ok(())
}

async fn ensure_column(
    pool: &SqlitePool,
    table: &str,
    column: &str,
    definition: &str,
) -> Result<()> {
    let pragma = format!("PRAGMA table_info({table})");
    let rows = sqlx::query(&pragma).fetch_all(pool).await?;
    let exists = rows.iter().any(|row| {
        row.try_get::<String, _>("name")
            .map(|name| name == column)
            .unwrap_or(false)
    });
    if !exists {
        let sql = format!("ALTER TABLE {table} ADD COLUMN {column} {definition}");
        sqlx::query(&sql).execute(pool).await?;
    }
    Ok(())
}

fn path_string(path: &Path) -> String {
    normalize_windows_verbatim_path(path.to_path_buf())
        .to_string_lossy()
        .replace('\\', "/")
}

fn normalize_windows_verbatim_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path
}

fn stable_uuid(value: &str) -> String {
    Uuid::new_v5(&Uuid::NAMESPACE_URL, value.as_bytes()).to_string()
}

fn session_summary_from_row(row: sqlx::sqlite::SqliteRow) -> SessionSummary {
    let metadata_json: Option<String> = row.try_get("metadata_json").ok();
    SessionSummary {
        id: row.get("id"),
        name: row.try_get("name").unwrap_or_default(),
        workspace_path: row.try_get("workspace_path").unwrap_or_default(),
        workspace_kind: row
            .try_get("workspace_kind")
            .unwrap_or_else(|_| "managed".to_string()),
        session_dir: row.try_get("session_dir").unwrap_or_default(),
        created_at: row.try_get("created_at").unwrap_or_default(),
        updated_at: row.try_get("updated_at").unwrap_or_default(),
        started_at: row.try_get("started_at").unwrap_or_default(),
        ended_at: row.try_get("ended_at").ok(),
        status: row.get("status"),
        initial_user_text: row.try_get("initial_user_text").unwrap_or_default(),
        last_message_preview: row.try_get("last_message_preview").unwrap_or_default(),
        metadata: metadata_json
            .as_deref()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .unwrap_or_else(|| serde_json::json!({})),
    }
}

fn model_from_row(row: sqlx::sqlite::SqliteRow) -> ModelRecord {
    ModelRecord {
        id: row.get("id"),
        provider_id: row.get("provider_id"),
        name: row.get("name"),
        api_model: row.get("api_model"),
        max_retries: row.try_get::<i64, _>("max_retries").unwrap_or(0).max(0) as usize,
        max_context_tokens: row
            .try_get::<i64, _>("max_context_tokens")
            .unwrap_or(0)
            .max(0) as usize,
        max_completion_tokens: row
            .try_get::<i64, _>("max_completion_tokens")
            .unwrap_or(0)
            .max(0) as usize,
        parallel_tool_calls: row
            .try_get::<Option<i64>, _>("parallel_tool_calls")
            .ok()
            .flatten()
            .map(|value| value != 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn creates_home_database_and_managed_session() {
        let tmp = tempfile::tempdir().unwrap();
        let home = DataHome::open(tmp.path()).await.unwrap();
        home.ping().await.unwrap();
        let paths = home
            .prepare_runtime_session(None, None, None)
            .await
            .unwrap();
        assert!(paths.workspace.starts_with(tmp.path().join("workspaces")));
        assert!(paths.session_dir.starts_with(tmp.path().join("sessions")));
        let sessions = home.list_sessions().await.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].workspace_kind, "managed");
        assert!(!paths.session_dir.join("session.sqlite").exists());
    }

    #[tokio::test]
    async fn restores_existing_session_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let home = DataHome::open(tmp.path().join("home")).await.unwrap();
        let workspace = tmp.path().join("project");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let created = home
            .prepare_runtime_session(Some("sid"), None, Some(workspace.clone()))
            .await
            .unwrap();
        let restored = home
            .prepare_runtime_session(Some("sid"), None, None)
            .await
            .unwrap();
        assert_eq!(restored.session_id, "sid");
        assert_eq!(restored.workspace, created.workspace);
        assert_eq!(restored.workspace_kind, WorkspaceKind::External);
    }

    #[tokio::test]
    async fn reads_timeline_from_session_scoped_sqlite() {
        let tmp = tempfile::tempdir().unwrap();
        let home = DataHome::open(tmp.path()).await.unwrap();
        let paths = home
            .prepare_runtime_session(Some("sid"), None, None)
            .await
            .unwrap();
        let log = home.open_session_log("sid").await.unwrap();
        log.start_session("sid", "hello", "main", 0);
        log.event(crate::storage::EventRecord {
            session_id: "sid".into(),
            run_id: "run-1".into(),
            event_type: "user_message".into(),
            turn: None,
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: serde_json::json!({"text": "hello"}),
        });
        log.flush().await;

        assert!(paths.session_dir.join("session.sqlite").exists());
        let items = home.load_chat_timeline("sid", None, 10).await.unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].content, "hello");
    }

    #[tokio::test]
    async fn stores_and_resolves_models() {
        let tmp = tempfile::tempdir().unwrap();
        let home = DataHome::open(tmp.path()).await.unwrap();
        let inline = InlineModelConfig {
            base_url: "https://example.test/v1".into(),
            key: "test-key".into(),
            model_id: "model-pro".into(),
            max_retries: 3,
            max_context_tokens: 100_000,
            max_completion_tokens: 4_000,
            parallel_tool_calls: Some(true),
        };
        let model_id = home.upsert_inline_model(&inline).await.unwrap();
        let parsed = Uuid::parse_str(&model_id).unwrap();
        assert_eq!(parsed.to_string(), model_id);
        let resolved = home.resolve_model(&model_id).await.unwrap();
        assert_eq!(resolved.base_url, "https://example.test/v1");
        assert_eq!(resolved.key, "test-key");
        assert_eq!(resolved.api_model, "model-pro");
        assert_eq!(resolved.max_retries, 3);
        assert_eq!(resolved.max_context_tokens, 100_000);
        assert_eq!(resolved.max_completion_tokens, 4_000);
        assert_eq!(resolved.parallel_tool_calls, Some(true));
    }

    #[tokio::test]
    async fn stores_session_model_selection() {
        let tmp = tempfile::tempdir().unwrap();
        let home = DataHome::open(tmp.path()).await.unwrap();
        home.prepare_runtime_session(Some("sid"), None, None)
            .await
            .unwrap();
        let model_id = Uuid::new_v4().to_string();
        home.set_session_model("sid", &model_id).await.unwrap();
        assert_eq!(home.session_model_id("sid").await.unwrap(), Some(model_id));
    }
}
