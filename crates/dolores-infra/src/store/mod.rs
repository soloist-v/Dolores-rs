//! One transaction boundary for a data space. Accepted writes outlive their callers.
pub mod artifacts;
pub use queries::{OutboxPage, TimelinePage};
mod codec;
mod queries;
#[cfg(test)]
mod tests;
mod writer;

use async_trait::async_trait;
use dolores_core::{commit::*, identity::*};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
};
use std::{
    collections::HashSet,
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{RwLock, mpsc, oneshot, watch},
    task::JoinHandle,
};

const QUEUE_CAPACITY: usize = 64;

#[derive(Clone)]
pub struct Store {
    inner: Arc<Inner>,
}
struct Inner {
    root: PathBuf,
    readers: SqlitePool,
    sender: mpsc::Sender<Write>,
    changed: watch::Sender<CommitSeq>,
    closing: AtomicBool,
    admission: RwLock<()>,
    sessions: Mutex<HashSet<SessionId>>,
    join: tokio::sync::Mutex<WriterTask>,
    artifacts: artifacts::ArtifactStore,
    ownership: Arc<Mutex<Option<File>>>,
}

enum WriterTask {
    Running(JoinHandle<CommitResult<()>>),
    Finished(CommitResult<()>),
}

struct SessionPermit {
    owner: Weak<Inner>,
    session: SessionId,
}
impl Drop for SessionPermit {
    fn drop(&mut self) {
        if let Some(owner) = self.owner.upgrade() {
            owner
                .sessions
                .lock()
                .expect("session permits")
                .remove(&self.session);
        }
    }
}

/// Exclusive capability, held by the session actor; never Clone.
pub struct SessionWriter {
    store: Store,
    permit: Arc<SessionPermit>,
}

#[derive(Clone)]
pub struct WorkWriter {
    store: Store,
    id: InvocationId,
}

enum WriteOp {
    Project(Project, Command),
    CreateSession(NewSession, Command),
    Session {
        permit: Arc<SessionPermit>,
        transaction: SessionTransaction,
    },
    Dispatch(InvocationId),
    Settle(InvocationId, WorkOutcome),
    RetainArtifact {
        permit: Arc<SessionPermit>,
        lease: artifacts::ArtifactLease,
        media_type: String,
    },
    Recover(HostBootId),
    PruneOutbox(StoreVersion),
    CollectArtifacts {
        artifacts: artifacts::ArtifactStore,
        grace: Duration,
        collected: oneshot::Sender<CommitResult<usize>>,
    },
    Shutdown,
}
struct Write {
    op: WriteOp,
    reply: oneshot::Sender<CommitResult<CommitReceipt>>,
}

pub(super) fn db_error(error: sqlx::Error) -> CommitError {
    match &error {
        sqlx::Error::RowNotFound => CommitError::NotFound("record".into()),
        sqlx::Error::ColumnDecode { .. }
        | sqlx::Error::Decode(_)
        | sqlx::Error::ColumnNotFound(_) => CommitError::Corrupt(error.to_string()),
        sqlx::Error::Database(db) if db.is_unique_violation() || db.is_foreign_key_violation() => {
            CommitError::Conflict(db.message().into())
        }
        _ => CommitError::Unavailable(error.to_string()),
    }
}

impl Store {
    /// Opens only the new versioned store; legacy import is an explicit operation.
    pub async fn open(root: impl AsRef<Path>) -> CommitResult<Self> {
        let root = root.as_ref().to_path_buf();
        tokio::fs::create_dir_all(&root).await.map_err(io_error)?;
        let ownership = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("store.lock"))
            .map_err(io_error)?;
        ownership
            .try_lock()
            .map_err(|error| CommitError::Conflict(format!("data space already owned: {error}")))?;
        let options = SqliteConnectOptions::new()
            .filename(root.join("data.sqlite3"))
            .create_if_missing(true)
            .foreign_keys(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Full)
            .busy_timeout(Duration::from_secs(5));
        let writers = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options.clone())
            .await
            .map_err(db_error)?;
        writer::initialize(&writers).await?;
        let readers = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(options.read_only(true))
            .await
            .map_err(db_error)?;
        let seq = queries::version(&readers).await?.seq;
        let artifacts = artifacts::ArtifactStore::open(root.join("artifacts")).await?;
        let (sender, receiver) = mpsc::channel(QUEUE_CAPACITY);
        let (changed, _) = watch::channel(seq);
        let ownership = Arc::new(Mutex::new(Some(ownership)));
        let join = tokio::spawn(writer::run(
            writers,
            receiver,
            changed.clone(),
            ownership.clone(),
        ));
        Ok(Self {
            inner: Arc::new(Inner {
                root,
                readers,
                sender,
                changed,
                closing: AtomicBool::new(false),
                admission: RwLock::new(()),
                sessions: Mutex::new(HashSet::new()),
                join: tokio::sync::Mutex::new(WriterTask::Running(join)),
                artifacts,
                ownership,
            }),
        })
    }

    pub fn root(&self) -> &Path {
        &self.inner.root
    }
    pub fn artifacts(&self) -> &artifacts::ArtifactStore {
        &self.inner.artifacts
    }

    /// This is a wakeup, not the notification source. Read the transactional outbox.
    pub fn subscribe_commits(&self) -> watch::Receiver<CommitSeq> {
        self.inner.changed.subscribe()
    }

    pub fn session_writer(&self, id: SessionId) -> CommitResult<SessionWriter> {
        if self.inner.closing.load(Ordering::Acquire) {
            return Err(CommitError::Unavailable("store is shutting down".into()));
        }
        if !self
            .inner
            .sessions
            .lock()
            .expect("session permits")
            .insert(id)
        {
            return Err(CommitError::Conflict(format!(
                "session {id} already has a writer"
            )));
        }
        Ok(SessionWriter {
            store: self.clone(),
            permit: Arc::new(SessionPermit {
                owner: Arc::downgrade(&self.inner),
                session: id,
            }),
        })
    }

    async fn write(&self, op: WriteOp) -> CommitResult<CommitReceipt> {
        let admission = self.inner.admission.read().await;
        if self.inner.closing.load(Ordering::Acquire) {
            return Err(CommitError::Unavailable("store is shutting down".into()));
        }
        let (reply, result) = oneshot::channel();
        self.inner
            .sender
            .send(Write { op, reply })
            .await
            .map_err(|_| CommitError::Unavailable("commit worker stopped".into()))?;
        drop(admission);
        // Dropping this waiter never cancels a command the writer has accepted.
        result
            .await
            .map_err(|_| CommitError::Unavailable("commit result lost; query its receipt".into()))?
    }

    pub async fn create_project(
        &self,
        project: Project,
        command: Command,
    ) -> CommitResult<CommitReceipt> {
        self.write(WriteOp::Project(project, command)).await
    }
    pub async fn create_session(
        &self,
        session: NewSession,
        command: Command,
    ) -> CommitResult<CommitReceipt> {
        self.write(WriteOp::CreateSession(session, command)).await
    }
    pub async fn recover(&self, boot: HostBootId) -> CommitResult<CommitReceipt> {
        self.write(WriteOp::Recover(boot)).await
    }

    pub async fn prune_outbox(&self, through: StoreVersion) -> CommitResult<CommitReceipt> {
        self.write(WriteOp::PruneOutbox(through)).await
    }

    /// The supervised writer owns collection even if this caller stops waiting.
    pub async fn collect_artifacts(&self, grace: Duration) -> CommitResult<usize> {
        let (collected, result) = oneshot::channel();
        self.write(WriteOp::CollectArtifacts {
            artifacts: self.inner.artifacts.clone(),
            grace,
            collected,
        })
        .await?;
        result
            .await
            .map_err(|_| CommitError::Unavailable("artifact collection result lost".into()))?
    }

    pub async fn shutdown_until(&self, deadline: tokio::time::Instant) -> CommitResult<()> {
        {
            let _admission = tokio::time::timeout_at(deadline, self.inner.admission.write())
                .await
                .map_err(|_| CommitError::Unavailable("store admission is still held".into()))?;
            if !self.inner.closing.swap(true, Ordering::AcqRel) {
                let (reply, _) = oneshot::channel();
                let sent = tokio::time::timeout_at(
                    deadline,
                    self.inner.sender.send(Write {
                        op: WriteOp::Shutdown,
                        reply,
                    }),
                )
                .await;
                match sent {
                    Ok(Ok(())) => {}
                    Ok(Err(_)) => {} // Join below reports the worker's actual result.
                    Err(_) => {
                        self.inner.closing.store(false, Ordering::Release);
                        return Err(CommitError::Unavailable(
                            "shutdown admission timed out".into(),
                        ));
                    }
                }
            }
        }
        let mut join = tokio::time::timeout_at(deadline, self.inner.join.lock())
            .await
            .map_err(|_| {
                CommitError::Unavailable("another shutdown still owns the worker".into())
            })?;
        if let WriterTask::Running(task) = &mut *join {
            let result = tokio::time::timeout_at(deadline, task).await.map_err(|_| {
                CommitError::Unavailable("commit worker still owns pending writes".into())
            })?;
            // A completed JoinHandle must never be polled twice, including after failure.
            *join = WriterTask::Finished(result.unwrap_or_else(|error| {
                Err(CommitError::Unavailable(format!(
                    "commit worker panicked: {error}"
                )))
            }));
        }
        if let WriterTask::Finished(result) = &*join {
            result.clone()?;
        }
        tokio::time::timeout_at(deadline, self.inner.readers.close())
            .await
            .map_err(|_| CommitError::Unavailable("queries still hold the store".into()))?;
        let mut ownership = self.inner.ownership.lock().expect("store ownership");
        if let Some(file) = ownership.as_ref() {
            // A concurrent fork may temporarily inherit the open file description.
            // Explicit unlock releases ownership before a successful shutdown returns.
            file.unlock().map_err(io_error)?;
        }
        ownership.take();
        Ok(())
    }
}

impl SessionWriter {
    pub async fn work_writer(&self, id: InvocationId) -> CommitResult<WorkWriter> {
        let work = self.store.work(id).await?.data;
        if work.session != self.permit.session {
            return Err(CommitError::Conflict(
                "invocation belongs to another session".into(),
            ));
        }
        Ok(WorkWriter {
            store: self.store.clone(),
            id,
        })
    }
    pub async fn retain_artifact(
        &mut self,
        lease: artifacts::ArtifactLease,
        media_type: String,
    ) -> CommitResult<CommitReceipt> {
        if !self.store.inner.artifacts.owns(&lease) {
            return Err(CommitError::Invalid(
                "artifact belongs to another store".into(),
            ));
        }
        self.store
            .write(WriteOp::RetainArtifact {
                permit: self.permit.clone(),
                lease,
                media_type,
            })
            .await
    }
}

#[async_trait]
impl SessionCommitter for SessionWriter {
    fn session_id(&self) -> SessionId {
        self.permit.session
    }
    async fn snapshot(&self) -> CommitResult<Snapshot<SessionSnapshot>> {
        self.store.session(self.permit.session).await
    }
    async fn commit(&mut self, transaction: SessionTransaction) -> CommitResult<CommitReceipt> {
        self.store
            .write(WriteOp::Session {
                permit: self.permit.clone(),
                transaction,
            })
            .await
    }
}

#[async_trait]
impl WorkCommitter for WorkWriter {
    fn invocation_id(&self) -> InvocationId {
        self.id
    }
    async fn dispatching(&self) -> CommitResult<CommitReceipt> {
        self.store.write(WriteOp::Dispatch(self.id)).await
    }
    async fn settle(&self, outcome: WorkOutcome) -> CommitResult<CommitReceipt> {
        self.store.write(WriteOp::Settle(self.id, outcome)).await
    }
}

fn io_error(error: std::io::Error) -> CommitError {
    CommitError::Unavailable(error.to_string())
}

/// Canonical JSON recursively orders maps before hashing command semantics.
pub fn command_fingerprint<T: serde::Serialize>(value: &T) -> CommitResult<[u8; 32]> {
    let mut value =
        serde_json::to_value(value).map_err(|error| CommitError::Invalid(error.to_string()))?;
    fn sort(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(map) => {
                map.sort_keys();
                for value in map.values_mut() {
                    sort(value);
                }
            }
            serde_json::Value::Array(items) => {
                for value in items {
                    sort(value);
                }
            }
            _ => {}
        }
    }
    sort(&mut value);
    let bytes =
        serde_json::to_vec(&value).map_err(|error| CommitError::Invalid(error.to_string()))?;
    Ok(*blake3::hash(&bytes).as_bytes())
}
