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
    session_pools: Arc<parking_lot::Mutex<HashMap<String, (SqlitePool, PathBuf)>>>,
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
        let id = generate_session_id();
        let dir = self.sessions_dir.join(id.as_str());
        let sess = create_session_store(id.clone(), dir.clone(), None).await?;
        self.session_pools
            .lock()
            .insert(id, (sess.conversation_pool().clone(), dir));
        Ok(sess)
    }
    pub async fn open_session(&self, session_id: &str) -> Result<SessionStore> {
        let (pool, dir) = match self.session_pools.lock().get(session_id).cloned() {
            None => (None, self.sessions_dir.join(session_id)),
            Some((pool, dir)) => (Some(pool), dir),
        };
        let sess = create_session_store(session_id.to_string(), dir, pool).await?;
        Ok(sess)
    }

    pub(crate) async fn close_session_pool(&self, session_id: &str) {
        let pool = self
            .session_pools
            .lock()
            .remove(session_id)
            .map(|(pool, _)| pool);
        if let Some(pool) = pool {
            pool.close().await;
        }
    }

    pub fn get_config(&self) -> Guard<Arc<Config>> {
        self.config.load()
    }

    pub async fn update_config(&self, config: Config) -> Result<()> {
        self.config.store(Arc::new(config));
        self.config.load().save(self.config_path.as_path()).await
    }
}
