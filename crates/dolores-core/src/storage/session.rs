use crate::database::crud::open_sqlite_pool;

use crate::database::model::{ConversationData, ConversationMediaData, Table, ToolCatalogData};
use crate::storage::{ConversationStore, PrivateDir};
use anyhow::Result;
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct SessionStore {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    root: PathBuf,
    session_id: String,
    conversation_db: PathBuf,
    private_dir: PrivateDir,
    processes_dir: PathBuf,
    subsessions_dir: PathBuf,
    conversation_pool: SqlitePool,
}

impl SessionStore {
    pub async fn open(
        id: String,
        root: impl AsRef<Path>,
        pool: Option<SqlitePool>,
    ) -> Result<Self> {
        let root = root.as_ref();
        tokio::fs::create_dir_all(root).await?;
        let private_dir = root.join("private");
        tokio::fs::create_dir_all(&private_dir).await?;
        let processes_dir = root.join("processes");
        tokio::fs::create_dir_all(&processes_dir).await?;
        let subsessions_dir = root.join("subsessions");
        tokio::fs::create_dir_all(&subsessions_dir).await?;
        let conversation_db = root.join("conversation.db");
        let pool = match pool {
            None => {
                let pool = open_sqlite_pool(&conversation_db).await?;
                ConversationData::create_schema(&pool).await?;
                ConversationMediaData::create_schema(&pool).await?;
                ToolCatalogData::create_schema(&pool).await?;
                pool
            }
            Some(a) => a,
        };
        Ok(Self {
            inner: Arc::new(Inner {
                root: root.to_path_buf(),
                session_id: id,
                conversation_db,
                private_dir: PrivateDir::new(private_dir),
                processes_dir,
                subsessions_dir,
                conversation_pool: pool,
            }),
        })
    }
    pub fn session_id(&self) -> &str {
        &self.inner.session_id
    }
    pub fn get_conversation_store(&self) -> ConversationStore {
        ConversationStore::new(
            self.inner.conversation_pool.clone(),
            self.inner.session_id.clone(),
        )
    }

    pub fn root(&self) -> &Path {
        self.inner.root.as_path()
    }

    pub fn private_dir(&self) -> &PrivateDir {
        &self.inner.private_dir
    }

    pub fn processes_dir(&self) -> &Path {
        self.inner.processes_dir.as_path()
    }

    pub fn subsessions_dir(&self) -> &Path {
        self.inner.subsessions_dir.as_path()
    }
    pub fn conversation_db(&self) -> &Path {
        &self.inner.conversation_db
    }
    /// Returns a clone of the underlying conversation `SqlitePool` so other
    /// components (e.g. `AgentLogger`) can talk to the `messages` table
    /// directly without going through the rest of `SessionStore`'s state.
    pub fn conversation_pool(&self) -> &SqlitePool {
        &self.inner.conversation_pool
    }

    pub async fn create_subsession(&self) -> Result<Self> {
        let id = generate_session_id();
        let root = self.inner.subsessions_dir.join(id.as_str());
        create_session_store(id, root, None).await
    }
}

pub fn generate_session_id() -> String {
    let id = uuid::Uuid::now_v7();
    id.to_string()
}

pub async fn create_session_store(
    id: String,
    session_dir: impl AsRef<Path>,
    pool: Option<SqlitePool>,
) -> Result<SessionStore> {
    tokio::fs::create_dir_all(&session_dir).await?;
    let sess = SessionStore::open(id, &session_dir, pool).await?;
    Ok(sess)
}
