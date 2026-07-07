use super::session::{SessionStore, create_session};
use crate::database::crud::open_sqlite_pool;
use crate::database::model::create_data_home_schema;
use anyhow::Result;
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct DataHome {
    root: PathBuf,
    pool: SqlitePool,
    sessions_dir: PathBuf,
    workspaces_dir: PathBuf,
    db_file: PathBuf,
}

impl PartialEq for DataHome {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root
    }
}

impl DataHome {
    pub async fn open(path: impl AsRef<Path>) -> Result<Self> {
        let root = path.as_ref().to_path_buf();
        let sessions_dir = root.join("sessions");
        tokio::fs::create_dir_all(&sessions_dir).await?;
        let workspaces_dir = root.join("workspaces");
        tokio::fs::create_dir_all(&workspaces_dir).await?;
        let db_file = root.join("data.db");
        let pool = open_sqlite_pool(&db_file).await?;
        create_data_home_schema(&pool).await?;
        Ok(Self {
            root,
            pool,
            sessions_dir,
            workspaces_dir,
            db_file,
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

    pub fn sessions_dir(&self) -> &Path {
        &self.sessions_dir
    }

    pub fn workspaces_dir(&self) -> &Path {
        &self.workspaces_dir
    }

    pub async fn create_workspace(&self) -> Result<PathBuf> {
        let workspace = self.workspaces_dir.join(uuid::Uuid::now_v7().to_string());
        tokio::fs::create_dir_all(&workspace).await?;
        Ok(workspace)
    }

    pub async fn create_session(&self) -> Result<SessionStore> {
        create_session(self.sessions_dir.as_path()).await
    }
}
