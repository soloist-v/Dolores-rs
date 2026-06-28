use crate::config::InlineModelConfig;
use crate::database::crud::{common::open_sqlite_pool, data_home as data_home_crud};
use crate::database::model::{
    McpServerRecord, ModelRecord, ProviderRecord, ResolvedModelConfig, RuntimeSessionPaths,
    SessionMetadata, SessionStatus, SessionSummary, WorkspaceKind,
};
use crate::storage::{ChatItemRecord, RunLog, SessionStore, ToolCallRecord};
use crate::utils::AsPosixPath;
use crate::utils::paths::current_exe_dir;
use anyhow::Result;
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[cfg(test)]
use crate::{
    database::model::{McpServerTransport, McpToolExposeMode},
    model::{ModelCapabilities, ModelModalities, ModelModality},
};

#[derive(Debug, Clone)]
pub(crate) struct DataHome {
    root: PathBuf,
    pool: SqlitePool,
}

#[derive(Debug, Clone, Default)]
pub struct DeleteSessionResult {
    pub deleted: bool,
    pub cleanup_errors: Vec<String>,
}

impl PartialEq for DataHome {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root
    }
}

impl DataHome {
    pub async fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let root = path.into();
        tokio::fs::create_dir_all(root.join("sessions")).await?;
        tokio::fs::create_dir_all(root.join("workspaces")).await?;
        let sqlite_path = root.join("data.sqlite");
        let pool = open_sqlite_pool(&sqlite_path).await?;
        data_home_crud::create_schema(&pool).await?;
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

    pub fn pool(&self) -> SqlitePool {
        self.pool.clone()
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
        data_home_crud::list_sessions(&self.pool).await
    }

    pub async fn delete_session_with_options(
        &self,
        session_id: &str,
        delete_workspace: bool,
    ) -> Result<DeleteSessionResult> {
        let Some(session) = self.get_session(session_id).await? else {
            return Ok(DeleteSessionResult::default());
        };
        data_home_crud::delete_session(&self.pool, session_id).await?;
        let session_dir = if session.session_dir.trim().is_empty() {
            self.root.join("sessions").join(session_id)
        } else {
            PathBuf::from(&session.session_dir)
        };
        let mut cleanup_errors = Vec::new();
        if let Err(exc) = remove_dir_if_under(&session_dir, &self.root.join("sessions")).await {
            cleanup_errors.push(format!(
                "failed to remove session directory {}: {exc:#}",
                session_dir.display()
            ));
        }
        if delete_workspace && !session.workspace_path.trim().is_empty() {
            let workspace_path = PathBuf::from(&session.workspace_path);
            let result = if session.workspace_kind == WorkspaceKind::Managed {
                remove_dir_if_under(&workspace_path, &self.root.join("workspaces")).await
            } else {
                remove_external_workspace_dir(&workspace_path).await
            };
            if let Err(exc) = result {
                cleanup_errors.push(format!(
                    "failed to remove workspace {}: {exc:#}",
                    workspace_path.display()
                ));
            }
        }
        Ok(DeleteSessionResult {
            deleted: true,
            cleanup_errors,
        })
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

    pub async fn load_chat_timeline_before(
        &self,
        session_id: &str,
        before_seq: i64,
        limit: i64,
    ) -> Result<Vec<ChatItemRecord>> {
        self.open_session_log(session_id)
            .await?
            .load_chat_timeline_before(session_id, before_seq, limit)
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

    pub async fn reset_session_from_user_chat_item(
        &self,
        session_id: &str,
        item_id: i64,
    ) -> Result<Option<String>> {
        let Some(session) = self.get_session(session_id).await? else {
            return Ok(None);
        };
        let run_log = self.open_session_log(session_id).await?;
        let Some(reset) = run_log
            .reset_from_user_chat_item(session_id, item_id)
            .await?
        else {
            return Ok(None);
        };
        let session_dir = if session.session_dir.trim().is_empty() {
            self.root.join("sessions").join(session_id)
        } else {
            PathBuf::from(session.session_dir)
        };
        let session_store = SessionStore::create(session_dir).await?;
        let input_text = session_store
            .reset_from_user_message_index(reset.user_message_index)
            .await?
            .filter(|text| !text.trim().is_empty())
            .unwrap_or(reset.input_text);
        self.update_session_preview(session_id, &reset.previous_preview)
            .await?;
        self.update_session_status(session_id, SessionStatus::Ready)
            .await?;
        Ok(Some(input_text))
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
            workspace_kind,
            session_dir: path_string(&session_dir),
            status: SessionStatus::Ready,
            metadata: serde_json::json!({}),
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
        data_home_crud::list_providers(&self.pool).await
    }

    pub async fn list_models(&self, provider_id: Option<&str>) -> Result<Vec<ModelRecord>> {
        data_home_crud::list_models(&self.pool, provider_id).await
    }

    pub async fn upsert_model(&self, model: ModelRecord) -> Result<()> {
        data_home_crud::upsert_model(&self.pool, model).await
    }

    pub async fn delete_model(&self, model_id: &str) -> Result<()> {
        data_home_crud::delete_model(&self.pool, model_id).await
    }

    pub async fn set_default_model(&self, model_id: &str) -> Result<()> {
        data_home_crud::set_default_model(&self.pool, model_id).await
    }

    pub async fn default_model_id(&self) -> Result<Option<String>> {
        data_home_crud::default_model_id(&self.pool).await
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
            capabilities: model.resolved_capabilities(),
            is_default: false,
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
            capabilities: model.resolved_capabilities(),
            max_retries: model.max_retries,
            max_context_tokens: model.max_context_tokens,
            max_completion_tokens: model.max_completion_tokens,
            parallel_tool_calls: model.parallel_tool_calls,
        })
    }

    pub async fn list_models_for_provider(&self, provider_id: &str) -> Result<Vec<ModelRecord>> {
        data_home_crud::list_models(&self.pool, Some(provider_id)).await
    }

    pub async fn upsert_provider(&self, provider: ProviderRecord) -> Result<()> {
        data_home_crud::upsert_provider(&self.pool, provider).await
    }

    pub async fn delete_provider(&self, provider_id: &str) -> Result<()> {
        data_home_crud::delete_provider(&self.pool, provider_id).await
    }

    pub async fn list_mcp_servers(&self) -> Result<Vec<McpServerRecord>> {
        data_home_crud::list_mcp_servers(&self.pool).await
    }

    pub async fn list_mcp_servers_by_names(
        &self,
        names: &[String],
    ) -> Result<Vec<McpServerRecord>> {
        data_home_crud::list_mcp_servers_by_names(&self.pool, names).await
    }

    pub async fn get_mcp_server_by_name(&self, name: &str) -> Result<Option<McpServerRecord>> {
        data_home_crud::get_mcp_server_by_name(&self.pool, name).await
    }

    pub async fn upsert_mcp_server(&self, server: McpServerRecord) -> Result<()> {
        data_home_crud::upsert_mcp_server(&self.pool, server).await
    }

    pub async fn delete_mcp_server(&self, server_id: &str) -> Result<()> {
        data_home_crud::delete_mcp_server(&self.pool, server_id).await
    }

    pub async fn set_session_model(&self, session_id: &str, model_id: &str) -> Result<()> {
        data_home_crud::set_session_model(&self.pool, session_id, model_id).await
    }

    pub async fn rename_session(&self, session_id: &str, name: &str) -> Result<()> {
        data_home_crud::rename_session(&self.pool, session_id, name).await
    }

    pub async fn session_model_id(&self, session_id: &str) -> Result<Option<String>> {
        data_home_crud::session_model_id(&self.pool, session_id).await
    }

    pub async fn resolve_model(&self, model_id: &str) -> Result<ResolvedModelConfig> {
        data_home_crud::resolve_model(&self.pool, model_id).await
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
        let workspace_kind = existing.workspace_kind;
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
        data_home_crud::ping(&self.pool).await
    }

    pub async fn update_session_run_started(
        &self,
        session_id: &str,
        initial_user_text: &str,
        private_dir_id: &str,
        root_generation_id: i64,
    ) -> Result<()> {
        data_home_crud::update_session_run_started(
            &self.pool,
            session_id,
            initial_user_text,
            private_dir_id,
            root_generation_id,
        )
        .await
    }

    pub async fn update_session_status(
        &self,
        session_id: &str,
        status: SessionStatus,
    ) -> Result<()> {
        data_home_crud::update_session_status(&self.pool, session_id, status).await
    }

    pub async fn update_session_preview(&self, session_id: &str, text: &str) -> Result<()> {
        data_home_crud::update_session_preview(&self.pool, session_id, text).await
    }

    async fn get_session(&self, session_id: &str) -> Result<Option<SessionSummary>> {
        data_home_crud::get_session(&self.pool, session_id).await
    }

    async fn upsert_session_metadata(&self, metadata: SessionMetadata) -> Result<()> {
        data_home_crud::upsert_session_metadata(&self.pool, metadata).await
    }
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

fn path_string(path: &Path) -> String {
    normalize_windows_verbatim_path(path.to_path_buf()).as_posix_path()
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

async fn remove_dir_if_under(path: &Path, allowed_root: &Path) -> Result<()> {
    if !tokio::fs::try_exists(path).await? {
        return Ok(());
    }
    let path = normalize_windows_verbatim_path(tokio::fs::canonicalize(path).await?);
    let allowed_root =
        normalize_windows_verbatim_path(tokio::fs::canonicalize(allowed_root).await?);
    if path != allowed_root && path.starts_with(&allowed_root) {
        tokio::fs::remove_dir_all(path).await?;
    }
    Ok(())
}

async fn remove_external_workspace_dir(path: &Path) -> Result<()> {
    if !tokio::fs::try_exists(path).await? {
        return Ok(());
    }
    let path = normalize_windows_verbatim_path(tokio::fs::canonicalize(path).await?);
    let metadata = tokio::fs::metadata(&path).await?;
    if !metadata.is_dir() {
        anyhow::bail!("workspace path is not a directory: {}", path.display());
    }
    let Some(parent) = path.parent() else {
        anyhow::bail!("refusing to remove filesystem root: {}", path.display());
    };
    if parent == path {
        anyhow::bail!("refusing to remove filesystem root: {}", path.display());
    }
    tokio::fs::remove_dir_all(path).await?;
    Ok(())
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
        assert_eq!(sessions[0].workspace_kind, WorkspaceKind::Managed);
        assert_eq!(sessions[0].status, SessionStatus::Ready);
        assert_eq!(sessions[0].metadata, serde_json::json!({}));
        assert!(!paths.session_dir.join("session.sqlite").exists());
    }

    #[tokio::test]
    async fn run_started_preserves_initial_user_text() {
        let tmp = tempfile::tempdir().unwrap();
        let home = DataHome::open(tmp.path()).await.unwrap();
        home.prepare_runtime_session(Some("sid"), None, None)
            .await
            .unwrap();

        home.update_session_run_started("sid", "first question", "main", 0)
            .await
            .unwrap();
        home.update_session_run_started("sid", "second question", "main", 0)
            .await
            .unwrap();

        let sessions = home.list_sessions().await.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].initial_user_text, "first question");
        assert_eq!(sessions[0].last_message_preview, "second question");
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
    async fn deletes_session_metadata_and_owned_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let home = DataHome::open(tmp.path()).await.unwrap();
        let paths = home
            .prepare_runtime_session(Some("sid"), None, None)
            .await
            .unwrap();
        assert!(paths.session_dir.exists());
        assert!(paths.workspace.exists());

        let result = home.delete_session_with_options("sid", true).await.unwrap();

        assert!(result.deleted);
        assert!(result.cleanup_errors.is_empty());
        assert!(home.list_sessions().await.unwrap().is_empty());
        assert!(!paths.session_dir.exists());
        assert!(!paths.workspace.exists());
    }

    #[tokio::test]
    async fn keeps_external_workspace_unless_requested() {
        let tmp = tempfile::tempdir().unwrap();
        let home = DataHome::open(tmp.path().join("home")).await.unwrap();
        let workspace = tmp.path().join("project");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        tokio::fs::write(workspace.join("README.md"), "hello")
            .await
            .unwrap();
        let paths = home
            .prepare_runtime_session(Some("sid"), None, Some(workspace.clone()))
            .await
            .unwrap();

        let result = home
            .delete_session_with_options("sid", false)
            .await
            .unwrap();

        assert!(result.deleted);
        assert!(result.cleanup_errors.is_empty());
        assert!(!paths.session_dir.exists());
        assert!(workspace.exists());
        assert!(workspace.join("README.md").exists());
    }

    #[tokio::test]
    async fn deletes_external_workspace_when_requested() {
        let tmp = tempfile::tempdir().unwrap();
        let home = DataHome::open(tmp.path().join("home")).await.unwrap();
        let workspace = tmp.path().join("project");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        tokio::fs::write(workspace.join("README.md"), "hello")
            .await
            .unwrap();
        home.prepare_runtime_session(Some("sid"), None, Some(workspace.clone()))
            .await
            .unwrap();

        let result = home.delete_session_with_options("sid", true).await.unwrap();

        assert!(result.deleted);
        assert!(result.cleanup_errors.is_empty());
        assert!(!workspace.exists());
    }

    #[tokio::test]
    async fn stores_and_resolves_models() {
        let tmp = tempfile::tempdir().unwrap();
        let home = DataHome::open(tmp.path()).await.unwrap();
        let inline = InlineModelConfig {
            base_url: "https://example.test/v1".into(),
            key: "test-key".into(),
            model_id: "model-pro".into(),
            modalities: ModelModalities::default(),
            max_retries: 3,
            max_context_tokens: Some(100_000),
            max_completion_tokens: Some(4_000),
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
        assert_eq!(resolved.max_context_tokens, Some(100_000));
        assert_eq!(resolved.max_completion_tokens, Some(4_000));
        assert_eq!(resolved.parallel_tool_calls, Some(true));
        assert_eq!(home.default_model_id().await.unwrap(), Some(model_id));
        assert!(home.list_models(None).await.unwrap()[0].is_default);
    }

    #[tokio::test]
    async fn stores_unset_model_token_limits() {
        let tmp = tempfile::tempdir().unwrap();
        let home = DataHome::open(tmp.path()).await.unwrap();
        let inline = InlineModelConfig {
            base_url: "https://example.test/v1".into(),
            key: "test-key".into(),
            model_id: "model-auto-limits".into(),
            modalities: ModelModalities::default(),
            max_retries: 3,
            max_context_tokens: None,
            max_completion_tokens: None,
            parallel_tool_calls: Some(true),
        };

        let model_id = home.upsert_inline_model(&inline).await.unwrap();
        let resolved = home.resolve_model(&model_id).await.unwrap();

        assert_eq!(resolved.max_context_tokens, None);
        assert_eq!(resolved.max_completion_tokens, None);
    }

    #[tokio::test]
    async fn stores_and_resolves_model_modalities() {
        let tmp = tempfile::tempdir().unwrap();
        let home = DataHome::open(tmp.path()).await.unwrap();
        let inline = InlineModelConfig {
            base_url: "https://example.test/v1".into(),
            key: "test-key".into(),
            model_id: "model-vision-audio".into(),
            modalities: ModelModalities {
                input: vec![
                    ModelModality::Text,
                    ModelModality::Image,
                    ModelModality::Audio,
                ],
                output: vec![ModelModality::Text],
            },
            max_retries: 3,
            max_context_tokens: Some(100_000),
            max_completion_tokens: Some(4_000),
            parallel_tool_calls: Some(true),
        };

        let model_id = home.upsert_inline_model(&inline).await.unwrap();
        let resolved = home.resolve_model(&model_id).await.unwrap();

        assert!(resolved.capabilities.supports_image_input());
        assert!(
            resolved
                .capabilities
                .supports_input_modality(ModelModality::Audio)
        );
        assert!(
            resolved
                .capabilities
                .supports_output_modality(ModelModality::Text)
        );
    }

    #[tokio::test]
    async fn stores_and_selects_mcp_servers() {
        let tmp = tempfile::tempdir().unwrap();
        let home = DataHome::open(tmp.path()).await.unwrap();
        let server = McpServerRecord {
            id: Uuid::new_v4().to_string(),
            name: "filesystem".into(),
            enabled: true,
            transport: McpServerTransport::Stdio,
            command: Some("npx".into()),
            args: vec![
                "-y".into(),
                "@modelcontextprotocol/server-filesystem".into(),
                ".".into(),
            ],
            cwd: Some("${workspace}".into()),
            env: serde_json::json!({"MCP_LOG_LEVEL": "info"}),
            url: None,
            headers: serde_json::json!({}),
            auth: None,
            timeout_ms: Some(120_000),
            connect_timeout_ms: Some(60_000),
            tools_include: vec!["read_file".into(), "list_directory".into()],
            tools_exclude: Vec::new(),
            expose: McpToolExposeMode::Direct,
            source: "user".into(),
            metadata: serde_json::json!({"note": "test server"}),
        };

        home.upsert_mcp_server(server.clone()).await.unwrap();

        let listed = home.list_mcp_servers().await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "filesystem");
        assert_eq!(listed[0].transport, McpServerTransport::Stdio);
        assert_eq!(listed[0].command.as_deref(), Some("npx"));
        assert_eq!(listed[0].args, server.args);
        assert_eq!(listed[0].env, serde_json::json!({"MCP_LOG_LEVEL": "info"}));
        assert_eq!(listed[0].timeout_ms, Some(120_000));
        assert_eq!(listed[0].tools_include, vec!["read_file", "list_directory"]);
        assert_eq!(
            listed[0].metadata,
            serde_json::json!({"note": "test server"})
        );

        let selected = home
            .list_mcp_servers_by_names(&["filesystem".into()])
            .await
            .unwrap();
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].id, server.id);

        let missing = home
            .list_mcp_servers_by_names(&["missing".into()])
            .await
            .unwrap_err();
        assert!(missing.to_string().contains("MCP server not found"));

        home.delete_mcp_server(&server.id).await.unwrap();
        assert!(home.list_mcp_servers().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn keeps_exactly_one_default_model() {
        let tmp = tempfile::tempdir().unwrap();
        let home = DataHome::open(tmp.path()).await.unwrap();
        let provider_id = Uuid::new_v4().to_string();
        home.upsert_provider(ProviderRecord {
            id: provider_id.clone(),
            name: "provider".into(),
            base_url: "https://example.test/v1".into(),
            key: "test-key".into(),
        })
        .await
        .unwrap();

        let first_id = Uuid::new_v4().to_string();
        home.upsert_model(ModelRecord {
            id: first_id.clone(),
            provider_id: provider_id.clone(),
            name: "first".into(),
            api_model: "first-model".into(),
            capabilities: ModelCapabilities::default(),
            is_default: false,
            max_retries: 3,
            max_context_tokens: Some(100_000),
            max_completion_tokens: Some(4_000),
            parallel_tool_calls: Some(true),
        })
        .await
        .unwrap();
        assert_eq!(
            home.default_model_id().await.unwrap(),
            Some(first_id.clone())
        );

        let second_id = Uuid::new_v4().to_string();
        home.upsert_model(ModelRecord {
            id: second_id.clone(),
            provider_id,
            name: "second".into(),
            api_model: "second-model".into(),
            capabilities: ModelCapabilities::default(),
            is_default: true,
            max_retries: 3,
            max_context_tokens: Some(100_000),
            max_completion_tokens: Some(4_000),
            parallel_tool_calls: Some(true),
        })
        .await
        .unwrap();
        assert_eq!(
            home.default_model_id().await.unwrap(),
            Some(second_id.clone())
        );

        home.delete_model(&second_id).await.unwrap();
        assert_eq!(home.default_model_id().await.unwrap(), Some(first_id));
    }

    #[tokio::test]
    async fn deletes_provider_models_and_repairs_default_model() {
        let tmp = tempfile::tempdir().unwrap();
        let home = DataHome::open(tmp.path()).await.unwrap();
        let first_provider = Uuid::new_v4().to_string();
        let second_provider = Uuid::new_v4().to_string();
        for provider_id in [&first_provider, &second_provider] {
            home.upsert_provider(ProviderRecord {
                id: provider_id.clone(),
                name: provider_id.clone(),
                base_url: "https://example.test/v1".into(),
                key: "test-key".into(),
            })
            .await
            .unwrap();
        }
        let first_model = Uuid::new_v4().to_string();
        let second_model = Uuid::new_v4().to_string();
        home.upsert_model(ModelRecord {
            id: first_model.clone(),
            provider_id: first_provider.clone(),
            name: "first".into(),
            api_model: "first-model".into(),
            capabilities: ModelCapabilities::default(),
            is_default: true,
            max_retries: 3,
            max_context_tokens: Some(100_000),
            max_completion_tokens: Some(4_000),
            parallel_tool_calls: Some(true),
        })
        .await
        .unwrap();
        home.upsert_model(ModelRecord {
            id: second_model.clone(),
            provider_id: second_provider.clone(),
            name: "second".into(),
            api_model: "second-model".into(),
            capabilities: ModelCapabilities::default(),
            is_default: false,
            max_retries: 3,
            max_context_tokens: Some(100_000),
            max_completion_tokens: Some(4_000),
            parallel_tool_calls: Some(true),
        })
        .await
        .unwrap();

        home.delete_provider(&first_provider).await.unwrap();

        assert_eq!(home.list_providers().await.unwrap().len(), 1);
        assert_eq!(home.list_models(None).await.unwrap().len(), 1);
        assert_eq!(home.default_model_id().await.unwrap(), Some(second_model));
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
        assert_eq!(
            home.session_model_id("sid").await.unwrap(),
            Some(model_id.clone())
        );
        assert_eq!(
            home.list_sessions().await.unwrap()[0].current_model_id,
            model_id
        );
    }
}
