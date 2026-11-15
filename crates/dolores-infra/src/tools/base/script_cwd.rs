use crate::tools::core::normalize_windows_verbatim_path;
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(super) async fn resolve_script_cwd(root: &Path, value: Option<&Value>) -> Result<PathBuf> {
    let requested = match value {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) if value.trim().is_empty() => None,
        Some(Value::String(value)) => Some(value.trim()),
        Some(_) => bail!("cwd must be a string"),
    };
    let is_absolute = requested
        .map(|value| Path::new(value).is_absolute())
        .unwrap_or(false);
    let candidate = match requested {
        Some(value) if is_absolute => PathBuf::from(value),
        Some(value) => root.join(value),
        None => root.to_path_buf(),
    };
    let canonical_root = normalize_windows_verbatim_path(
        tokio::fs::canonicalize(root)
            .await
            .with_context(|| format!("workspace does not exist: {}", root.display()))?,
    );
    let resolved = normalize_windows_verbatim_path(
        tokio::fs::canonicalize(&candidate)
            .await
            .with_context(|| format!("cwd does not exist: {}", candidate.display()))?,
    );
    if !is_absolute && !resolved.starts_with(&canonical_root) {
        bail!("cwd escapes workspace: {}", resolved.display());
    }
    if !tokio::fs::metadata(&resolved).await?.is_dir() {
        bail!("cwd is not a directory: {}", resolved.display());
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[tokio::test]
    async fn cwd_resolves_relative_directories_and_allows_explicit_absolute_paths() {
        let workspace = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(workspace.path().join("nested")).unwrap();
        std::fs::write(workspace.path().join("file"), "test").unwrap();
        let nested = resolve_script_cwd(workspace.path(), Some(&json!("nested")))
            .await
            .unwrap();
        assert_eq!(
            nested,
            normalize_windows_verbatim_path(
                workspace.path().join("nested").canonicalize().unwrap()
            )
        );
        assert!(
            resolve_script_cwd(workspace.path(), Some(&json!(outside.path())))
                .await
                .is_ok()
        );
        for invalid in [json!("file"), json!(42), json!("../")] {
            assert!(
                resolve_script_cwd(workspace.path(), Some(&invalid))
                    .await
                    .is_err()
            );
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.path(), workspace.path().join("link")).unwrap();
            assert!(
                resolve_script_cwd(workspace.path(), Some(&json!("link")))
                    .await
                    .is_err()
            );
        }
    }
}
