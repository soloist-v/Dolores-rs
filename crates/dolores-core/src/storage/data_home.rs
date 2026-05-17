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
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_home_sessions_updated ON sessions(updated_at);")
        .execute(pool)
        .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_home_sessions_status ON sessions(status);")
        .execute(pool)
        .await?;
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
}
