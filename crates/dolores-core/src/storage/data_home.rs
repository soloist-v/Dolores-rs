use super::session::{SessionStore, create_session};
use crate::config::Config;
use crate::database::crud::open_sqlite_pool;
use crate::database::model::create_data_home_schema;
use anyhow::Result;
use arc_swap::{ArcSwap, Guard};
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct DataHome {
    root: PathBuf,
    pool: SqlitePool,
    sessions_dir: PathBuf,
    workspaces_dir: PathBuf,
    db_file: PathBuf,
    config_path: PathBuf,
    config: Arc<ArcSwap<Config>>,
}

impl PartialEq for DataHome {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root
    }
}

impl DataHome {
    pub(crate) async fn open(path: impl AsRef<Path>) -> Result<Self> {
        let root = path.as_ref().to_path_buf();
        let sessions_dir = root.join("sessions");
        tokio::fs::create_dir_all(&sessions_dir).await?;
        let workspaces_dir = root.join("workspaces");
        tokio::fs::create_dir_all(&workspaces_dir).await?;
        let db_file = root.join("data.db");
        let pool = open_sqlite_pool(&db_file).await?;
        create_data_home_schema(&pool).await?;
        let config_path = root.join("config.toml");
        let config = if config_path.exists() {
            let cfg = match Config::load(config_path.as_path()).await {
                Ok(a) => a,
                Err(e) => {
                    crate::error!("Failed to load config: {}", e);
                    Config::default()
                }
            };
            Arc::new(ArcSwap::from_pointee(cfg))
        } else {
            Arc::new(ArcSwap::from_pointee(Config::default()))
        };
        Ok(Self {
            root,
            pool,
            sessions_dir,
            workspaces_dir,
            db_file,
            config_path,
            config,
        })
    }
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn db_path(&self) -> &Path {
        &self.db_file
    }

    pub(crate) fn db_pool(&self) -> &SqlitePool {
        &self.pool
    }

    pub(crate) fn sessions_dir(&self) -> &Path {
        &self.sessions_dir
    }

    pub(crate) fn workspaces_dir(&self) -> &Path {
        &self.workspaces_dir
    }

    pub(crate) async fn create_workspace(&self) -> Result<PathBuf> {
        let workspace = self.workspaces_dir.join(uuid::Uuid::now_v7().to_string());
        tokio::fs::create_dir_all(&workspace).await?;
        Ok(workspace)
    }

    pub(crate) async fn create_session(&self) -> Result<SessionStore> {
        create_session(self.sessions_dir.as_path()).await
    }

    pub(crate) fn get_config(&self) -> Guard<Arc<Config>> {
        self.config.load()
    }

    pub(crate) async fn update_config(&self, config: Config) -> Result<()> {
        self.config.store(Arc::new(config));
        self.config.load().save(self.config_path.as_path()).await
    }
}
