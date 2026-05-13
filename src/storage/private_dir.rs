use anyhow::{Result, bail};
use regex::Regex;
use serde::Serialize;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize)]
pub struct PrivateDirSearchHit {
    pub path: String,
    pub line_number: usize,
    pub snippet: String,
}

#[derive(Debug, Clone)]
pub struct PrivateDir {
    pub root: PathBuf,
    max_depth: usize,
    max_files: usize,
    allowed_categories: Vec<String>,
}

impl PrivateDir {
    pub async fn create(root: PathBuf) -> Result<Self> {
        tokio::fs::create_dir_all(&root).await?;
        Ok(Self {
            root,
            max_depth: 4,
            max_files: 30,
            allowed_categories: vec![
                "notes".into(),
                "summaries".into(),
                "codebase".into(),
                "artifacts".into(),
            ],
        })
    }

    pub async fn describe_for_prompt(&self) -> String {
        format!(
            "private_dir: {}\nThis is the Agent's private directory, separate from user-facing project files.\nCurrent file count: {}\nDirectory summary: {}",
            self.root.display(),
            self.file_count().await,
            self.summary(8).await
        )
    }

    pub async fn summary(&self, max_entries: usize) -> String {
        let files = self.list_files().await;
        if files.is_empty() {
            return "empty".into();
        }
        let head = files
            .iter()
            .take(max_entries)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if files.len() > max_entries {
            format!("{head}, ... (+{} more)", files.len() - max_entries)
        } else {
            head
        }
    }

    pub async fn list_files(&self) -> Vec<String> {
        let mut out = Vec::new();
        collect_files_async(&self.root, &self.root, &mut out).await;
        out.sort();
        out
    }

    pub async fn file_count(&self) -> usize {
        self.list_files().await.len()
    }

    pub async fn read_file_if_exists(&self, path: &str) -> Option<String> {
        self.read_file(path).await.ok()
    }

    pub async fn read_file(&self, path: &str) -> Result<String> {
        Ok(tokio::fs::read_to_string(self.resolve(path).await?).await?)
    }

    pub async fn write_file(&self, path: &str, content: &str) -> Result<String> {
        let path = self.resolve(path).await?;
        if !tokio::fs::try_exists(&path).await? && self.file_count().await >= self.max_files {
            bail!("private_dir file limit reached");
        }
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::write(&path, content).await?;
        Ok(path
            .strip_prefix(&self.root)?
            .to_string_lossy()
            .replace('\\', "/"))
    }

    pub async fn absolute_path(&self, path: &str) -> Result<String> {
        Ok(tokio::fs::canonicalize(self.resolve(path).await?)
            .await?
            .display()
            .to_string())
    }

    pub fn suggest_path(&self, category: &str, title: &str, extension: &str) -> Result<String> {
        let category = category.trim().to_lowercase();
        if !self.allowed_categories.contains(&category) {
            bail!("unsupported private_dir category: {category}");
        }
        let slug = slugify(title).unwrap_or_else(|| Uuid::new_v4().to_string()[..8].to_string());
        let ext = if extension.starts_with('.') {
            extension.to_string()
        } else {
            format!(".{extension}")
        };
        Ok(format!("{category}/{slug}{ext}"))
    }

    async fn resolve(&self, requested_path: &str) -> Result<PathBuf> {
        let requested_path = Path::new(requested_path.trim());
        let root = lexical_normalize(&self.root);
        let (path, relative_path) = if requested_path.is_absolute() {
            let normalized = lexical_normalize(requested_path);
            if !normalized.starts_with(&root) {
                bail!("private_dir path escapes root");
            }
            let relative_path = normalized.strip_prefix(&root)?.to_path_buf();
            (normalized, relative_path)
        } else {
            (self.root.join(requested_path), requested_path.to_path_buf())
        };

        let parts = relative_path.components().collect::<Vec<_>>();
        if parts.is_empty() || parts.len() > self.max_depth {
            bail!("private_dir path is empty or too deep");
        }
        let normalized = relative_path.to_string_lossy().replace('\\', "/");
        if normalized.contains("..") || normalized.contains("./") {
            bail!("private_dir path must not traverse directories");
        }
        let first = normalized.split('/').next().unwrap_or_default().to_string();
        if !self.allowed_categories.contains(&first) {
            bail!("private_dir path category is not allowed");
        }
        let parent = path.parent().unwrap_or(&self.root);
        tokio::fs::create_dir_all(parent).await?;
        let root = tokio::fs::canonicalize(&self.root).await?;
        let parent_real = tokio::fs::canonicalize(parent).await?;
        if !parent_real.starts_with(&root) {
            bail!("private_dir path escapes root");
        }
        Ok(path)
    }
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

async fn collect_files_async(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let root = root.to_path_buf();
    let dir = dir.to_path_buf();
    let Ok(mut files) = tokio::task::spawn_blocking(move || {
        let mut out = Vec::new();
        collect_files_blocking(&root, &dir, &mut out);
        out
    })
    .await
    else {
        return;
    };
    out.append(&mut files);
}

fn collect_files_blocking(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files_blocking(root, &path, out);
        } else if path.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

fn slugify(value: &str) -> Option<String> {
    let re = Regex::new(r"[^a-zA-Z0-9_-]+").ok()?;
    let slug = re
        .replace_all(&value.trim().to_lowercase(), "-")
        .trim_matches('-')
        .to_string();
    if slug.is_empty() {
        None
    } else {
        Some(slug.chars().take(64).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn accepts_absolute_paths_inside_root() {
        let tmp = tempfile::tempdir().unwrap();
        let private_dir = PrivateDir::create(tmp.path().join("private"))
            .await
            .unwrap();
        let absolute = private_dir
            .root
            .join("artifacts")
            .join("absolute-path-test.txt");
        let written = private_dir
            .write_file(&absolute.to_string_lossy(), "hello")
            .await
            .unwrap();
        assert_eq!(written, "artifacts/absolute-path-test.txt");
        let content = private_dir
            .read_file(&absolute.to_string_lossy())
            .await
            .unwrap();
        assert_eq!(content, "hello");
    }

    #[tokio::test]
    async fn rejects_absolute_paths_outside_root() {
        let tmp = tempfile::tempdir().unwrap();
        let private_dir = PrivateDir::create(tmp.path().join("private"))
            .await
            .unwrap();
        let outside = tmp.path().join("outside").join("file.txt");
        let err = private_dir
            .write_file(&outside.to_string_lossy(), "nope")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("escapes root"));
    }
}
