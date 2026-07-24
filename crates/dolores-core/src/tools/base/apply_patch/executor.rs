use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::tools::core::{resolve_under_workspace_no_create_async, workspace_relative};

use super::matcher::apply_chunks;
use super::parser::Hunk;

struct VirtualFile {
    original: Option<String>,
    current: Option<String>,
}

pub(super) async fn execute_patch(root: &Path, hunks: &[Hunk]) -> Result<Value> {
    let canonical_root = tokio::fs::canonicalize(root)
        .await
        .with_context(|| format!("failed to resolve workspace {}", root.display()))?;
    let mut files = BTreeMap::<PathBuf, VirtualFile>::new();
    let mut moves = Vec::new();

    // Build the complete virtual result before performing the first write.
    for hunk in hunks {
        match hunk {
            Hunk::Add { path, content } => {
                let resolved = resolve_path(&canonical_root, path).await?;
                ensure_loaded(&mut files, &resolved).await?;
                files.get_mut(&resolved).expect("loaded path").current = Some(content.clone());
            }
            Hunk::Delete { path } => {
                let resolved = resolve_path(&canonical_root, path).await?;
                ensure_loaded(&mut files, &resolved).await?;
                let file = files.get_mut(&resolved).expect("loaded path");
                if file.current.is_none() {
                    bail!("cannot delete missing file {}", display_path(path));
                }
                file.current = None;
            }
            Hunk::Update {
                path,
                move_to,
                chunks,
            } => {
                let source = resolve_path(&canonical_root, path).await?;
                ensure_loaded(&mut files, &source).await?;
                let current = files
                    .get(&source)
                    .and_then(|file| file.current.as_deref())
                    .ok_or_else(|| {
                        anyhow::anyhow!("cannot update missing file {}", display_path(path))
                    })?;
                let updated = apply_chunks(current, &display_path(path), chunks)?;

                if let Some(move_to) = move_to {
                    let destination = resolve_path(&canonical_root, move_to).await?;
                    if destination == source {
                        bail!(
                            "move destination must differ from source {}",
                            display_path(path)
                        );
                    }
                    ensure_loaded(&mut files, &destination).await?;
                    files.get_mut(&destination).expect("loaded path").current = Some(updated);
                    files.get_mut(&source).expect("loaded path").current = None;
                    moves.push(json!({
                        "from": display_path(path),
                        "to": display_path(move_to),
                    }));
                } else {
                    files.get_mut(&source).expect("loaded path").current = Some(updated);
                }
            }
        }
    }

    let mut writes = Vec::new();
    let mut deletes = Vec::new();
    for (path, file) in files {
        match (file.original, file.current) {
            (None, Some(content)) => writes.push((path, content, true)),
            (Some(original), Some(content)) if original != content => {
                writes.push((path, content, false));
            }
            (Some(_), None) => deletes.push(path),
            (None, None) | (Some(_), Some(_)) => {}
        }
    }

    let mut added = Vec::new();
    let mut modified = Vec::new();
    for (path, content, is_new) in writes {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await.with_context(|| {
                format!("failed to create parent directories for {}", path.display())
            })?;
        }
        tokio::fs::write(&path, content)
            .await
            .with_context(|| format!("failed to write {}", path.display()))?;
        let relative = workspace_relative(&canonical_root, &path);
        if is_new {
            added.push(relative);
        } else {
            modified.push(relative);
        }
    }

    let mut deleted = Vec::new();
    for path in deletes {
        tokio::fs::remove_file(&path)
            .await
            .with_context(|| format!("failed to delete {}", path.display()))?;
        deleted.push(workspace_relative(&canonical_root, &path));
    }

    let changed_count = added.len() + modified.len() + deleted.len();
    Ok(json!({
        "status": if changed_count == 0 { "no_changes" } else { "ok" },
        "changed_count": changed_count,
        "added": added,
        "modified": modified,
        "deleted": deleted,
        "moved": moves,
    }))
}

async fn resolve_path(root: &Path, path: &Path) -> Result<PathBuf> {
    let value = path.to_string_lossy();
    if value.trim().is_empty() {
        bail!("patch path must not be empty");
    }
    resolve_under_workspace_no_create_async(root, &value)
        .await
        .map_err(anyhow::Error::from)
}

async fn ensure_loaded(files: &mut BTreeMap<PathBuf, VirtualFile>, path: &Path) -> Result<()> {
    if files.contains_key(path) {
        return Ok(());
    }
    let content = match tokio::fs::metadata(path).await {
        Ok(metadata) if metadata.is_file() => Some(
            tokio::fs::read_to_string(path)
                .await
                .with_context(|| format!("failed to read UTF-8 file {}", path.display()))?,
        ),
        Ok(_) => bail!("patch target is not a regular file: {}", path.display()),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => {
            return Err(error).with_context(|| format!("failed to inspect {}", path.display()));
        }
    };
    files.insert(
        path.to_path_buf(),
        VirtualFile {
            original: content.clone(),
            current: content,
        },
    );
    Ok(())
}

fn display_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::base::apply_patch::parser::parse_patch;

    #[tokio::test]
    async fn applies_add_update_move_and_delete() {
        let root = tempfile::tempdir().unwrap();
        tokio::fs::write(root.path().join("source.txt"), "before\n")
            .await
            .unwrap();
        tokio::fs::write(root.path().join("deleted.txt"), "gone\n")
            .await
            .unwrap();
        let hunks = parse_patch(
            "*** Begin Patch\n\
             *** Add File: nested/added.txt\n\
             +added\n\
             *** Update File: source.txt\n\
             *** Move to: moved.txt\n\
             @@\n\
             -before\n\
             +after\n\
             *** Delete File: deleted.txt\n\
             *** End Patch",
        )
        .unwrap();

        let output = execute_patch(root.path(), &hunks).await.unwrap();

        assert_eq!(output["status"], "ok");
        assert_eq!(output["changed_count"], 4);
        assert_eq!(
            tokio::fs::read_to_string(root.path().join("nested/added.txt"))
                .await
                .unwrap(),
            "added\n"
        );
        assert_eq!(
            tokio::fs::read_to_string(root.path().join("moved.txt"))
                .await
                .unwrap(),
            "after\n"
        );
        assert!(!root.path().join("source.txt").exists());
        assert!(!root.path().join("deleted.txt").exists());
    }

    #[tokio::test]
    async fn semantic_failure_writes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let hunks = parse_patch(
            "*** Begin Patch\n\
             *** Add File: created.txt\n\
             +created\n\
             *** Update File: missing.txt\n\
             @@\n\
             -before\n\
             +after\n\
             *** End Patch",
        )
        .unwrap();

        let error = execute_patch(root.path(), &hunks).await.unwrap_err();

        assert!(error.to_string().contains("cannot update missing file"));
        assert!(!root.path().join("created.txt").exists());
    }

    #[tokio::test]
    async fn rejects_paths_outside_workspace_before_writing() {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("workspace");
        tokio::fs::create_dir(&workspace).await.unwrap();
        let hunks = parse_patch(
            "*** Begin Patch\n\
             *** Add File: created.txt\n\
             +created\n\
             *** Add File: ../outside.txt\n\
             +outside\n\
             *** End Patch",
        )
        .unwrap();

        let error = execute_patch(&workspace, &hunks).await.unwrap_err();

        assert!(error.to_string().contains("escapes workspace"));
        assert!(!workspace.join("created.txt").exists());
        assert!(!root.path().join("outside.txt").exists());
    }

    #[tokio::test]
    async fn supports_multiple_hunks_for_the_same_virtual_file() {
        let root = tempfile::tempdir().unwrap();
        let hunks = parse_patch(
            "*** Begin Patch\n\
             *** Add File: generated.txt\n\
             +before\n\
             *** Update File: generated.txt\n\
             @@\n\
             -before\n\
             +after\n\
             *** End Patch",
        )
        .unwrap();

        execute_patch(root.path(), &hunks).await.unwrap();

        assert_eq!(
            tokio::fs::read_to_string(root.path().join("generated.txt"))
                .await
                .unwrap(),
            "after\n"
        );
    }
}
