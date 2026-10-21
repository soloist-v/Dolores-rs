use crate::tools::core::error::ToolError;
use crate::utils::AsPosixPath;
use std::path::{Component, Path, PathBuf};

pub mod error;
pub mod handler;
pub mod registry;

pub fn resolve_read_path(root: &Path, requested_path: &str) -> PathBuf {
    let requested = Path::new(requested_path);
    if requested.is_absolute() {
        requested.to_path_buf()
    } else {
        root.join(requested)
    }
}

pub fn workspace_relative(root: &Path, path: &Path) -> String {
    let root = normalize_windows_verbatim_path(root.to_path_buf());
    let path = normalize_windows_verbatim_path(path.to_path_buf());
    path.strip_prefix(&root).unwrap_or(&path).as_posix_path()
}

pub fn normalize_windows_verbatim_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path
}

/// Normalize a path lexically (resolving `.` and `..`) without touching the
/// filesystem. Used as a fast, side-effect-free guard before any I/O.
pub fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(Component::ParentDir.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Resolve a write target under the workspace `root`.
///
/// Both relative and absolute paths are accepted; the only constraint is that the
/// final location must stay inside the workspace. Relative paths resolve from
/// `root`, absolute paths are used as-is. `..` traversal is allowed as long as it
/// does not escape the workspace. A lexical pre-check guards against creating
/// directories outside the workspace before the canonicalized check runs.
pub async fn resolve_under_workspace_async(
    root: &Path,
    relative_path: &str,
) -> Result<PathBuf, ToolError> {
    let requested = Path::new(relative_path);
    let requested_abs = if requested.is_absolute() {
        requested.to_path_buf()
    } else {
        root.join(requested)
    };
    // Resolve `.`/`..` lexically so traversal cannot escape the later checks.
    let lexical = normalize_lexically(&requested_abs);

    let canonical_root = match tokio::fs::canonicalize(root).await {
        Ok(root) => root,
        Err(_) => root.to_path_buf(),
    };

    // Guard against filesystem side effects (create_dir_all) outside the
    // workspace: canonicalize the deepest existing ancestor and ensure it stays
    // within the workspace before creating anything. Canonicalizing avoids
    // Windows verbatim-prefix (`\\?\`) vs plain-path comparison mismatches.
    let mut ancestor = lexical.as_path();
    let canonical_ancestor = loop {
        match tokio::fs::canonicalize(ancestor).await {
            Ok(path) => break path,
            Err(_) => match ancestor.parent() {
                Some(parent) => ancestor = parent,
                None => break ancestor.to_path_buf(),
            },
        }
    };
    if !canonical_ancestor.starts_with(&canonical_root) {
        return Err(ToolError::other(format!(
            "Path escapes workspace root: {relative_path}"
        )));
    }

    let resolved = if tokio::fs::try_exists(&lexical).await? {
        tokio::fs::canonicalize(&lexical).await?
    } else {
        let parent = lexical.parent().unwrap_or(&canonical_root);
        tokio::fs::create_dir_all(parent).await?;
        tokio::fs::canonicalize(parent)
            .await?
            .join(lexical.file_name().unwrap_or_default())
    };
    if !resolved.starts_with(&canonical_root) {
        return Err(ToolError::other(format!(
            "Path escapes workspace root: {relative_path}"
        )));
    }
    Ok(resolved)
}

/// Resolve a path under the workspace without creating any directories.
///
/// This is intended for edit-style operations that must inspect the target
/// before deciding whether a write is valid. Missing path components are
/// resolved relative to the deepest existing, canonicalized ancestor so
/// symlink escapes are still rejected without mutating the filesystem.
pub async fn resolve_under_workspace_no_create_async(
    root: &Path,
    relative_path: &str,
) -> Result<PathBuf, ToolError> {
    let requested = Path::new(relative_path);
    let requested_abs = if requested.is_absolute() {
        requested.to_path_buf()
    } else {
        root.join(requested)
    };
    let lexical = normalize_lexically(&requested_abs);
    let canonical_root = tokio::fs::canonicalize(root).await?;

    let mut ancestor = lexical.as_path();
    let canonical_ancestor = loop {
        match tokio::fs::canonicalize(ancestor).await {
            Ok(path) => break path,
            Err(_) => match ancestor.parent() {
                Some(parent) => ancestor = parent,
                None => {
                    return Err(ToolError::other(format!(
                        "Path escapes workspace root: {relative_path}"
                    )));
                }
            },
        }
    };
    if !canonical_ancestor.starts_with(&canonical_root) {
        return Err(ToolError::other(format!(
            "Path escapes workspace root: {relative_path}"
        )));
    }
    let suffix = lexical
        .strip_prefix(ancestor)
        .unwrap_or_else(|_| Path::new(""));
    let resolved = if suffix.as_os_str().is_empty() {
        canonical_ancestor
    } else {
        canonical_ancestor.join(suffix)
    };
    if !resolved.starts_with(&canonical_root) {
        return Err(ToolError::other(format!(
            "Path escapes workspace root: {relative_path}"
        )));
    }
    Ok(resolved)
}
