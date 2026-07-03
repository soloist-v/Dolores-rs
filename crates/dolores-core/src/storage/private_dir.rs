use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub(crate) struct PrivateDir {
    root: PathBuf,
}

impl PrivateDir {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { root: path.into() }
    }

    pub fn root(&self) -> &Path {
        self.root.as_path()
    }

    pub async fn creat_attachments_dir(&self, suffix: &str) -> std::io::Result<PathBuf> {
        let path = self.root.join("attachments").join(suffix);
        tokio::fs::create_dir_all(&path).await?;
        Ok(path)
    }
}
