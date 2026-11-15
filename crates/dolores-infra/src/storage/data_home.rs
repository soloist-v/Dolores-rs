use super::session::{SessionStore, create_session_store, generate_session_id};
use crate::config::Config;
use crate::database::crud::open_sqlite_pool;
use crate::database::model::create_data_home_schema;
use anyhow::Result;
use arc_swap::{ArcSwap, Guard};
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct DataHome {
    root: PathBuf,
    pool: SqlitePool,
    mcp_servers_dir: PathBuf,
    sessions_dir: PathBuf,
    session_pools: Arc<tokio::sync::Mutex<HashMap<String, SessionStore>>>,
    workspaces_dir: PathBuf,
    test_dir: TestDir,
    db_file: PathBuf,
    config_path: PathBuf,
    config: Arc<ArcSwap<Config>>,
}
#[derive(Debug, Clone)]
pub struct TestDir {
    session: PathBuf,
    workspace: PathBuf,
}

impl TestDir {
    pub async fn create(base: &Path) -> Self {
        let session = base.join("session");
        let workspace = base.join("workspace");
        if let Err(e) = tokio::fs::create_dir_all(&session).await {
            crate::error!("failed to create session dir: {}", e);
        }
        if let Err(e) = tokio::fs::create_dir_all(&workspace).await {
            crate::error!("failed to create workspace dir: {}", e);
        }
        Self { session, workspace }
    }

    pub fn session(&self) -> &Path {
        &self.session
    }

    pub fn workspace(&self) -> &Path {
        &self.workspace
    }
}

impl PartialEq for DataHome {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root
    }
}

impl DataHome {
    pub async fn open(path: impl AsRef<Path>) -> Result<Self> {
        let root = path.as_ref().to_path_buf();
        let mcp_servers_dir = root.join("mcp-servers");
        tokio::fs::create_dir_all(&mcp_servers_dir).await?;
        let sessions_dir = root.join("sessions");
        tokio::fs::create_dir_all(&sessions_dir).await?;
        let workspaces_dir = root.join("workspaces");
        tokio::fs::create_dir_all(&workspaces_dir).await?;
        let test_dir = root.join("test");
        tokio::fs::create_dir_all(&test_dir).await?;
        let db_file = root.join("data.db");
        let pool = open_sqlite_pool(&db_file).await?;
        create_data_home_schema(&pool).await?;
        let config_path = root.join("config.toml");
        let config = if config_path.exists() {
            let cfg = Config::load(config_path.as_path())
                .await
                .unwrap_or_else(|e| {
                    crate::error!("Failed to load config: {}", e);
                    Config::default()
                });
            Arc::new(ArcSwap::from_pointee(cfg))
        } else {
            Arc::new(ArcSwap::from_pointee(Config::default()))
        };
        let test_dir = TestDir::create(&test_dir).await;
        Ok(Self {
            root,
            pool,
            mcp_servers_dir,
            sessions_dir,
            session_pools: Arc::new(Default::default()),
            workspaces_dir,
            test_dir,
            db_file,
            config_path,
            config,
        })
    }
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn db_path(&self) -> &Path {
        &self.db_file
    }

    pub fn db_pool(&self) -> &SqlitePool {
        &self.pool
    }

    pub fn mcp_servers_dir(&self) -> &Path {
        &self.mcp_servers_dir
    }

    pub fn sessions_dir(&self) -> &Path {
        &self.sessions_dir
    }

    pub fn workspaces_dir(&self) -> &Path {
        &self.workspaces_dir
    }
    pub fn test_dir(&self) -> &TestDir {
        &self.test_dir
    }

    pub async fn create_workspace(&self) -> Result<PathBuf> {
        let workspace = self.workspaces_dir.join(uuid::Uuid::now_v7().to_string());
        tokio::fs::create_dir_all(&workspace).await?;
        Ok(workspace)
    }

    pub async fn create_session(&self) -> Result<SessionStore> {
        self.create_session_with_id(generate_session_id()).await
    }
    pub(crate) async fn create_session_with_id(&self, id: String) -> Result<SessionStore> {
        let dir = self.sessions_dir.join(id.as_str());
        let sess = create_session_store(id.clone(), dir.clone(), None).await?;
        self.session_pools.lock().await.insert(id, sess.clone());
        Ok(sess)
    }
    pub async fn open_session(&self, session_id: &str) -> Result<SessionStore> {
        let mut cache = self.session_pools.lock().await;
        if let Some(session) = cache.get(session_id) {
            return Ok(session.clone());
        }
        let directory: Option<String> =
            sqlx::query_scalar("SELECT session_dir FROM sessions WHERE id=?")
                .bind(session_id)
                .fetch_optional(&self.pool)
                .await?;
        let directory = directory
            .map(PathBuf::from)
            .unwrap_or_else(|| self.sessions_dir.join(session_id));
        let session = SessionStore::open_existing(session_id.to_owned(), directory).await?;
        cache.insert(session_id.into(), session.clone());
        Ok(session)
    }
    pub async fn close_session_pool(&self, session_id: &str) {
        if let Some(session) = self.session_pools.lock().await.remove(session_id) {
            session.close_pools().await;
        }
    }
    /// Explicit host startup maintenance, performed before agents are assembled.
    pub async fn prepare_conversations(&self) -> Result<()> {
        use dolores_core::agent::journal::AgentJournal;
        self.recover_creations().await?;
        sqlx::query("CREATE TABLE IF NOT EXISTS conversation_maintenance(session_id TEXT PRIMARY KEY,status TEXT NOT NULL,detail TEXT)").execute(&self.pool).await?;
        let imports_exist: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='conversation_imports')",
        )
        .fetch_one(&self.pool)
        .await?;
        if imports_exist {
            let pending: Vec<(String, String, String)> = sqlx::query_as(
                "SELECT command_key,session_id,name FROM conversation_imports WHERE phase<>'ready'",
            )
            .fetch_all(&self.pool)
            .await?;
            for (key, id, name) in pending {
                let source = self.sessions_dir.join(&id).join("import-source.sqlite");
                if let Ok(bytes) = tokio::fs::read(source).await {
                    if let Err(error) = self.import_conversation(&key, &name, &bytes).await {
                        crate::warn!("archive recovery pending for {id}: {error:#}");
                    }
                }
            }
        }
        let sessions: Vec<(String, String)> = sqlx::query_as("SELECT id,session_dir FROM sessions")
            .fetch_all(&self.pool)
            .await?;
        for (id, directory) in sessions {
            let path = PathBuf::from(directory).join("conversation.db");
            let result = async {
                crate::storage::conversation::migration::migrate(&path, &id).await?;
                let session = self.open_session(&id).await?;
                let journal = crate::agent::journal::SqliteAgentJournal::new(
                    session,
                    Some(self.pool.clone()),
                );
                journal.open(&id).await?;
                journal.close().await?;
                Ok::<_, anyhow::Error>(())
            }
            .await;
            let (status, detail) = match result {
                Ok(()) => ("ready", None),
                Err(error) => {
                    crate::warn!("conversation maintenance failed for {id}: {error:#}");
                    ("failed", Some(format!("{error:#}")))
                }
            };
            sqlx::query("INSERT INTO conversation_maintenance VALUES(?,?,?) ON CONFLICT(session_id) DO UPDATE SET status=excluded.status,detail=excluded.detail").bind(id).bind(status).bind(detail).execute(&self.pool).await?;
        }
        Ok(())
    }

    pub async fn reconcile_conversation_projections(&self) -> Result<()> {
        let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM sessions")
            .fetch_all(&self.pool)
            .await?;
        for id in ids {
            if let Ok(store) = self.open_session(&id).await {
                if let Err(error) = crate::agent::journal::SqliteAgentJournal::reconcile_projection(
                    &store, &self.pool,
                )
                .await
                {
                    crate::debug!("conversation projection pending for {id}: {error:#}");
                }
            }
        }
        Ok(())
    }
    pub fn get_config(&self) -> Guard<Arc<Config>> {
        self.config.load()
    }

    pub async fn update_config(&self, config: Config) -> Result<()> {
        self.config.store(Arc::new(config));
        self.config.load().save(self.config_path.as_path()).await
    }
}
