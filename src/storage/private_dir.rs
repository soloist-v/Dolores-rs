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
    pub fn new(root: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&root)?;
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

    pub fn describe_for_prompt(&self) -> String {
        format!(
            "private_dir: {}\nThis is the Agent's private directory, separate from user-facing project files.\nCurrent file count: {}\nDirectory summary: {}",
            self.root.display(),
            self.file_count(),
            self.summary(8)
        )
    }

    pub fn summary(&self, max_entries: usize) -> String {
        let files = self.list_files();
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

    pub fn list_files(&self) -> Vec<String> {
        let mut out = Vec::new();
        collect_files(&self.root, &self.root, &mut out);
        out.sort();
        out
    }

    pub fn file_count(&self) -> usize {
        self.list_files().len()
    }

    pub fn read_file_if_exists(&self, relative_path: &str) -> Option<String> {
        self.read_file(relative_path).ok()
    }

    pub fn read_file(&self, relative_path: &str) -> Result<String> {
        Ok(std::fs::read_to_string(self.resolve(relative_path)?)?)
    }

    pub fn write_file(&self, relative_path: &str, content: &str) -> Result<String> {
        let path = self.resolve(relative_path)?;
        if !path.exists() && self.file_count() >= self.max_files {
            bail!("private_dir file limit reached");
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, content)?;
        Ok(path
            .strip_prefix(&self.root)?
            .to_string_lossy()
            .replace('\\', "/"))
    }

    pub fn absolute_path(&self, relative_path: &str) -> Result<String> {
        Ok(self
            .resolve(relative_path)?
            .canonicalize()?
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

    fn resolve(&self, relative_path: &str) -> Result<PathBuf> {
        let path = Path::new(relative_path.trim());
        if path.is_absolute() {
            bail!("private_dir path must be relative");
        }
        let parts = path.components().collect::<Vec<_>>();
        if parts.is_empty() || parts.len() > self.max_depth {
            bail!("private_dir path is empty or too deep");
        }
        let normalized = path.to_string_lossy().replace('\\', "/");
        if normalized.contains("..") || normalized.contains("./") {
            bail!("private_dir path must not traverse directories");
        }
        let first = normalized.split('/').next().unwrap_or_default().to_string();
        if !self.allowed_categories.contains(&first) {
            bail!("private_dir path category is not allowed");
        }
        let joined = self.root.join(path);
        let root = self.root.canonicalize()?;
        let parent = joined.parent().unwrap_or(&self.root);
        std::fs::create_dir_all(parent)?;
        let parent_real = parent.canonicalize()?;
        if !parent_real.starts_with(&root) {
            bail!("private_dir path escapes root");
        }
        Ok(joined)
    }
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, out);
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
