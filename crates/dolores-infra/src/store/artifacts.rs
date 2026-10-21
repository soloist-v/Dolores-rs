//! Content-addressed bytes. A live lease prevents collection before DB attachment.
use super::io_error;
use dolores_core::commit::{CommitError, CommitResult};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Weak},
    time::{Duration, SystemTime},
};
use tokio::{io::AsyncWriteExt, sync::Mutex};

#[derive(Clone)]
pub struct ArtifactStore {
    inner: Arc<Inner>,
}
struct Inner {
    root: PathBuf,
    pins: Mutex<HashMap<String, Weak<Pin>>>,
}
struct Pin {
    hash: String,
    len: u64,
}

#[derive(Clone)]
pub struct ArtifactLease {
    owner: Arc<Inner>,
    pin: Arc<Pin>,
}
impl ArtifactLease {
    pub fn hash(&self) -> &str {
        &self.pin.hash
    }
    pub fn len(&self) -> u64 {
        self.pin.len
    }
    pub fn is_empty(&self) -> bool {
        self.pin.len == 0
    }
    pub async fn read(&self) -> CommitResult<Vec<u8>> {
        let bytes = tokio::fs::read(self.owner.root.join(&self.pin.hash))
            .await
            .map_err(io_error)?;
        if bytes.len() as u64 != self.pin.len
            || blake3::hash(&bytes).to_hex().as_str() != self.pin.hash
        {
            return Err(CommitError::Corrupt(format!(
                "artifact {} failed content verification",
                self.pin.hash
            )));
        }
        Ok(bytes)
    }
}

impl ArtifactStore {
    pub(super) async fn open(root: PathBuf) -> CommitResult<Self> {
        tokio::fs::create_dir_all(&root).await.map_err(io_error)?;
        Ok(Self {
            inner: Arc::new(Inner {
                root,
                pins: Mutex::new(HashMap::new()),
            }),
        })
    }
    pub(super) fn owns(&self, lease: &ArtifactLease) -> bool {
        Arc::ptr_eq(&self.inner, &lease.owner)
    }

    pub async fn put(&self, bytes: &[u8]) -> CommitResult<ArtifactLease> {
        let hash = blake3::hash(bytes).to_hex().to_string();
        let mut pins = self.inner.pins.lock().await;
        if let Some(pin) = pins.get(&hash).and_then(Weak::upgrade) {
            return Ok(ArtifactLease {
                owner: self.inner.clone(),
                pin,
            });
        }
        let target = self.inner.root.join(&hash);
        if tokio::fs::try_exists(&target).await.map_err(io_error)? {
            let existing = tokio::fs::read(&target).await.map_err(io_error)?;
            if existing != bytes {
                return Err(CommitError::Corrupt(format!("artifact {hash} is corrupt")));
            }
        } else {
            let temporary = self
                .inner
                .root
                .join(format!(".tmp-{}", uuid::Uuid::now_v7()));
            let mut file = tokio::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
                .await
                .map_err(io_error)?;
            file.write_all(bytes).await.map_err(io_error)?;
            file.sync_all().await.map_err(io_error)?;
            drop(file);
            publish(&temporary, &target).await?;
        }
        // A previous attempt may have published the name but failed to sync it.
        sync_file(&target).await?;
        sync_directory(&self.inner.root).await?;
        let pin = Arc::new(Pin {
            hash: hash.clone(),
            len: bytes.len() as u64,
        });
        pins.retain(|_, pin| pin.strong_count() != 0);
        pins.insert(hash, Arc::downgrade(&pin));
        Ok(ArtifactLease {
            owner: self.inner.clone(),
            pin,
        })
    }

    pub async fn get(&self, hash: &str) -> CommitResult<ArtifactLease> {
        validate_hash(hash)?;
        let mut pins = self.inner.pins.lock().await;
        if let Some(pin) = pins.get(hash).and_then(Weak::upgrade) {
            return Ok(ArtifactLease {
                owner: self.inner.clone(),
                pin,
            });
        }
        let bytes = tokio::fs::read(self.inner.root.join(hash))
            .await
            .map_err(io_error)?;
        if blake3::hash(&bytes).to_hex().as_str() != hash {
            return Err(CommitError::Corrupt(format!(
                "artifact {hash} failed content verification"
            )));
        }
        sync_file(&self.inner.root.join(hash)).await?;
        sync_directory(&self.inner.root).await?;
        let pin = Arc::new(Pin {
            hash: hash.into(),
            len: bytes.len() as u64,
        });
        pins.insert(hash.into(), Arc::downgrade(&pin));
        Ok(ArtifactLease {
            owner: self.inner.clone(),
            pin,
        })
    }

    /// Called only by the serialized store writer, after reading committed refs.
    pub(super) async fn collect(
        &self,
        referenced: &HashSet<String>,
        grace: Duration,
    ) -> CommitResult<usize> {
        let mut pins = self.inner.pins.lock().await;
        let mut entries = tokio::fs::read_dir(&self.inner.root)
            .await
            .map_err(io_error)?;
        let mut removed = 0;
        while let Some(entry) = entries.next_entry().await.map_err(io_error)? {
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_artifact = validate_hash(&name).is_ok();
            if !is_artifact && !name.starts_with(".tmp-") {
                continue;
            }
            if referenced.contains(&name)
                || pins.get(&name).is_some_and(|pin| pin.strong_count() > 0)
            {
                continue;
            }
            let metadata = entry.metadata().await.map_err(io_error)?;
            if !metadata.is_file() {
                continue;
            }
            let age = SystemTime::now()
                .duration_since(metadata.modified().map_err(io_error)?)
                .unwrap_or_default();
            if age < grace {
                continue;
            }
            tokio::fs::remove_file(entry.path())
                .await
                .map_err(io_error)?;
            removed += 1;
        }
        pins.retain(|_, pin| pin.strong_count() != 0);
        if removed != 0 {
            sync_directory(&self.inner.root).await?;
        }
        Ok(removed)
    }
}

fn validate_hash(hash: &str) -> CommitResult<()> {
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(CommitError::Invalid("invalid artifact hash".into()));
    }
    Ok(())
}

async fn sync_directory(path: &Path) -> CommitResult<()> {
    #[cfg(unix)]
    {
        tokio::fs::File::open(path)
            .await
            .map_err(io_error)?
            .sync_all()
            .await
            .map_err(io_error)?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

async fn sync_file(path: &Path) -> CommitResult<()> {
    tokio::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .await
        .map_err(io_error)?
        .sync_all()
        .await
        .map_err(io_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use std::task::Poll;

    #[tokio::test]
    async fn cancelled_collection_waiter_cannot_release_the_supervised_gc_operation() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(temp.path()).await.unwrap();
        let artifact = store.artifacts().put(b"orphan").await.unwrap();
        let path = temp.path().join("artifacts").join(artifact.hash());
        drop(artifact);
        // Hold GC at its real filesystem boundary after queue admission.
        let pins = store.artifacts().inner.pins.lock().await;
        let mut collection = Box::pin(store.collect_artifacts(Duration::ZERO));
        assert!(matches!(
            futures_util::poll!(collection.as_mut()),
            Poll::Pending
        ));
        drop(collection);
        assert!(matches!(
            store
                .shutdown_until(tokio::time::Instant::now() + Duration::from_millis(30))
                .await,
            Err(CommitError::Unavailable(_))
        ));
        assert!(matches!(
            Store::open(temp.path()).await,
            Err(CommitError::Conflict(_))
        ));
        drop(pins);
        store
            .shutdown_until(tokio::time::Instant::now() + Duration::from_secs(5))
            .await
            .unwrap();
        assert!(!path.exists());
    }
}

async fn publish(temporary: &Path, target: &Path) -> CommitResult<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::{
            Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW},
            core::PCWSTR,
        };
        let temporary: Vec<u16> = temporary.as_os_str().encode_wide().chain(Some(0)).collect();
        let target: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
        tokio::task::spawn_blocking(move || {
            // The temp file is already synced and on the same volume. Request a
            // completed durable move instead of silently skipping directory sync.
            unsafe {
                MoveFileExW(
                    PCWSTR(temporary.as_ptr()),
                    PCWSTR(target.as_ptr()),
                    MOVEFILE_WRITE_THROUGH,
                )
            }
            .map_err(|error| {
                CommitError::Unavailable(format!("artifact publication failed: {error}"))
            })
        })
        .await
        .map_err(|error| CommitError::Unavailable(format!("artifact publisher failed: {error}")))?
    }
    #[cfg(unix)]
    {
        tokio::fs::rename(temporary, target).await.map_err(io_error)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = (temporary, target);
        Err(CommitError::Unavailable(
            "durable artifact publication is unsupported on this platform".into(),
        ))
    }
}
