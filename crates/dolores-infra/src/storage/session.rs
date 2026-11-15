use crate::database::crud::open_sqlite_pool;

use crate::database::model::create_agent_schema;
use crate::storage::PrivateDir;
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
    read_pool: SqlitePool,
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
                crate::storage::conversation::schema::initialize(&pool, &id).await?;
                create_agent_schema(&pool).await?;
                pool
            }
            Some(pool) => {
                anyhow::ensure!(
                    pool.connect_options().get_filename() == conversation_db.as_path(),
                    "supplied pool must belong to the session conversation database"
                );
                crate::storage::conversation::schema::initialize(&pool, &id).await?;
                create_agent_schema(&pool).await?;
                pool
            }
        };
        let read_pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(
                sqlx::sqlite::SqliteConnectOptions::new()
                    .filename(&conversation_db)
                    .read_only(true)
                    .create_if_missing(false),
            )
            .await?;
        Ok(Self {
            inner: Arc::new(Inner {
                root: root.to_path_buf(),
                session_id: id,
                conversation_db,
                private_dir: PrivateDir::new(private_dir),
                processes_dir,
                subsessions_dir,
                conversation_pool: pool,
                read_pool,
            }),
        })
    }
    /// History opening never creates, initializes, migrates or repairs a database.
    pub async fn open_existing(id: String, root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref().to_path_buf();
        let conversation_db = root.join("conversation.db");
        anyhow::ensure!(
            conversation_db.is_file(),
            "conversation database does not exist"
        );
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                sqlx::sqlite::SqliteConnectOptions::new()
                    .filename(&conversation_db)
                    .create_if_missing(false)
                    .synchronous(sqlx::sqlite::SqliteSynchronous::Full)
                    .foreign_keys(true)
                    .busy_timeout(std::time::Duration::from_secs(30)),
            )
            .await?;
        crate::storage::conversation::schema::validate(&pool, &id).await?;
        let read_pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(
                sqlx::sqlite::SqliteConnectOptions::new()
                    .filename(&conversation_db)
                    .read_only(true)
                    .create_if_missing(false),
            )
            .await?;
        Ok(Self {
            inner: Arc::new(Inner {
                private_dir: PrivateDir::new(root.join("private")),
                processes_dir: root.join("processes"),
                subsessions_dir: root.join("subsessions"),
                root,
                session_id: id,
                conversation_db,
                conversation_pool: pool,
                read_pool,
            }),
        })
    }
    pub fn read_pool(&self) -> &SqlitePool {
        &self.inner.read_pool
    }
    pub async fn close_pools(&self) {
        self.inner.read_pool.close().await;
        self.inner.conversation_pool.close().await;
    }
    pub fn session_id(&self) -> &str {
        &self.inner.session_id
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
        self.create_subsession_with_id(id).await
    }
    pub(crate) async fn create_subsession_with_id(&self, id: String) -> Result<Self> {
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
