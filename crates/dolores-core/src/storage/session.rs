use crate::database::crud::open_sqlite_pool;

use crate::database::model::{ConversationData, ConversationMediaData, Table};
use crate::storage::{ConversationStore, PrivateDir};
use anyhow::Result;
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub(crate) struct SessionStore {
    root: PathBuf,
    session_id: String,
    conversation_db: PathBuf,
    private_dir: PrivateDir,
    processes_dir: PathBuf,
    subsessions_dir: PathBuf,
    conversation_pool: SqlitePool,
}

impl SessionStore {
    pub(crate) async fn create(id: String, root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref();
        tokio::fs::create_dir_all(root).await?;
        let private_dir = root.join("private");
        tokio::fs::create_dir_all(&private_dir).await?;
        let processes_dir = root.join("processes");
        tokio::fs::create_dir_all(&processes_dir).await?;
        let subsessions_dir = root.join("subsessions");
        tokio::fs::create_dir_all(&subsessions_dir).await?;
        let conversation_db = root.join("conversation.db");
        let pool = open_sqlite_pool(&conversation_db).await?;
        ConversationData::create_schema(&pool).await?;
        ConversationMediaData::create_schema(&pool).await?;
        Ok(Self {
            root: root.to_path_buf(),
            session_id: id,
            conversation_db,
            private_dir: PrivateDir::new(private_dir),
            processes_dir,
            subsessions_dir,
            conversation_pool: pool,
        })
    }
    pub(crate) fn session_id(&self) -> &str {
        &self.session_id
    }
    pub(crate) fn get_conversation_store(&self) -> ConversationStore {
        ConversationStore::new(self.conversation_pool.clone(), self.session_id.clone())
    }

    pub(crate) fn root(&self) -> &Path {
        self.root.as_path()
    }

    pub(crate) fn private_dir(&self) -> &PrivateDir {
        &self.private_dir
    }

    pub(crate) fn processes_dir(&self) -> &Path {
        self.processes_dir.as_path()
    }

    pub(crate) fn subsessions_dir(&self) -> &Path {
        self.subsessions_dir.as_path()
    }
    pub(crate) fn conversation_db(&self) -> &Path {
        &self.conversation_db
    }
    /// Returns a clone of the underlying conversation `SqlitePool` so other
    /// components (e.g. `AgentLogger`) can talk to the `messages` table
    /// directly without going through the rest of `SessionStore`'s state.
    pub(crate) fn conversation_pool(&self) -> &SqlitePool {
        &self.conversation_pool
    }

    pub(crate) async fn create_subsession(&self) -> Result<Self> {
        create_session(self.subsessions_dir.as_path()).await
    }
}

pub(crate) async fn create_session(sessions_dir: impl AsRef<Path>) -> Result<SessionStore> {
    let id = uuid::Uuid::now_v7();
    let id = id.to_string();
    let session_dir = sessions_dir.as_ref().join(id.as_str());
    tokio::fs::create_dir_all(&session_dir).await?;
    let sess = SessionStore::create(id, &session_dir).await?;
    Ok(sess)
}
