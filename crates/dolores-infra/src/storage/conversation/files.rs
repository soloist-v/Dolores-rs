//! Immutable session-owned bytes. SQLite owns reachability; this store owns
//! durable publication. The host holds `lock` until its transaction commits.
use anyhow::{Context, Result, ensure};
use sqlx::{Row, SqliteConnection, SqlitePool};
use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct FileStore {
    root: PathBuf,
}

pub struct FileGuard(File);
impl Drop for FileGuard {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.0);
    }
}
impl FileStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
    pub fn for_pool(pool: &SqlitePool) -> Result<Self> {
        let options = pool.connect_options();
        let path = options.get_filename();
        ensure!(
            path != Path::new(":memory:"),
            "conversation files require an on-disk session"
        );
        Ok(Self::new(
            path.parent().context("database has no session directory")?,
        ))
    }
    pub async fn for_connection(connection: &mut SqliteConnection) -> Result<Self> {
        let rows = sqlx::query("PRAGMA database_list")
            .fetch_all(connection)
            .await?;
        let path: String = rows
            .iter()
            .find(|r| r.get::<String, _>("name") == "main")
            .context("missing main database")?
            .get("file");
        ensure!(
            !path.is_empty(),
            "conversation files require an on-disk session"
        );
        Ok(Self::new(
            Path::new(&path)
                .parent()
                .context("missing session directory")?,
        ))
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn relative(id: &str) -> Result<String> {
        ensure!(
            id.len() == 64
                && id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "invalid file identity"
        );
        Ok(format!("files/{}/{id}", &id[..2]))
    }
    pub fn path(&self, id: &str) -> Result<PathBuf> {
        let relative = Self::relative(id)?;
        // Check every existing component; imported symlinks must never escape
        // the session even if their target happens to have the expected hash.
        for component in [
            self.root.join("files"),
            self.root.join("files").join(&id[..2]),
            self.root.join(&relative),
        ] {
            if let Ok(metadata) = std::fs::symlink_metadata(&component) {
                ensure!(
                    !metadata.file_type().is_symlink(),
                    "symlink in managed file path"
                );
            }
        }
        Ok(self.root.join(relative))
    }
    pub async fn lock(&self) -> Result<FileGuard> {
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || {
            let file = OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(root.join("conversation.files.lock"))?;
            fs2::FileExt::lock_exclusive(&file)?;
            Ok(FileGuard(file))
        })
        .await?
    }
    pub fn publish(&self, bytes: &[u8]) -> Result<String> {
        let id = blake3::hash(bytes).to_hex().to_string();
        let path = self.path(&id)?;
        let directory = path.parent().unwrap();
        std::fs::create_dir_all(directory)?;
        let staging = self.root.join("files/.staging");
        std::fs::create_dir_all(&staging)?;
        ensure!(
            !std::fs::symlink_metadata(&staging)?
                .file_type()
                .is_symlink(),
            "symlink in staging path"
        );
        if path.exists() {
            self.read(&id, bytes.len() as u64)?;
            // An earlier process may have stopped after publication but before
            // syncing the directory. Reuse must establish durability too.
            OpenOptions::new().write(true).open(&path)?.sync_all()?;
        } else {
            let mut temporary = tempfile::NamedTempFile::new_in(&staging)?;
            temporary.write_all(bytes)?;
            temporary.as_file().sync_all()?;
            match temporary.persist_noclobber(&path) {
                Ok(_) => {}
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
                    self.read(&id, bytes.len() as u64)?;
                }
                Err(e) => return Err(e.error.into()),
            }
        }
        sync_directory(directory)?;
        sync_directory(&self.root.join("files"))?;
        sync_directory(&self.root)?;
        Ok(id)
    }
    pub fn read(&self, id: &str, size: u64) -> Result<Vec<u8>> {
        let path = self.path(id)?;
        let bytes =
            std::fs::read(&path).with_context(|| format!("missing conversation file {id}"))?;
        ensure!(
            bytes.len() as u64 == size && blake3::hash(&bytes).to_hex().as_str() == id,
            "conversation file {id} failed content verification"
        );
        Ok(bytes)
    }
}
pub fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
pub async fn lock(pool: &SqlitePool) -> Result<FileGuard> {
    FileStore::for_pool(pool)?.lock().await
}
