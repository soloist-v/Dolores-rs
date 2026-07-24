use crate::tools::core::error::ToolError;
use crate::tools::core::handler::{SideEffect, ToolHandler, ToolSchema};
use crate::tools::core::{
    normalize_lexically, normalize_windows_verbatim_path, workspace_relative,
};
use crate::tools::{ToolHandlerOutput, ToolInvocationContext};
use anyhow::bail;
use async_trait::async_trait;
use glob::glob;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

const DEFAULT_DELETE_LIMIT: usize = 200;
const MAX_DELETE_LIMIT: usize = 1_000;
const PROTECTED_DELETE_DIRS: &[&str] = &[".git", ".dolores"];

struct DeleteCandidate {
    path: PathBuf,
}

enum DeleteTargetDecision {
    Delete { is_dir: bool },
    Skip(&'static str),
}
pub const NAME: &'static str = "delete_path";
pub fn make(root: impl AsRef<Path>) -> Box<dyn ToolHandler> {
    let root = root.as_ref();
    let root = root.to_path_buf();
    Box::new(DeletePath { root })
}
pub struct DeletePath {
    root: PathBuf,
}

#[async_trait]
impl ToolHandler for DeletePath {
    fn name(&self) -> &str {
        NAME
    }

    fn aliases(&self) -> &'static [&'static str] {
        &[
            "delete-file",
            "delete-dir",
            "delete-path",
            "delete_file",
            "delete_path",
        ]
    }

    fn toolset(&self) -> &'static str {
        "base"
    }

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: NAME.to_string(),
            description: "Delete files or directories under the workspace. Prefer this over shell commands for deletion because it refuses paths outside the workspace and protects .git/.dolores. Use dry_run=true to preview pattern matches.".to_string(),
            parameters: json!({
            "path": "string optional -- file or directory path to delete; relative paths resolve from the workspace, absolute paths are allowed as long as they stay inside the workspace",
            "pattern": "string optional -- glob pattern to delete multiple paths; relative patterns resolve from the workspace, absolute patterns are allowed but only matches inside the workspace are deleted",
            "recursive": "boolean optional -- required to delete directories",
            "dry_run": "boolean optional -- preview matched targets without deleting",
            "limit": "integer optional -- maximum pattern matches, default 200, max 1000"
        }),
            strict: None,
        }
    }

    async fn execute(
        &self,
        args: Value,
        _ctx: &ToolInvocationContext,
    ) -> Result<ToolHandlerOutput, ToolError> {
        delete_path_impl(self.root.clone(), args).await
    }

    fn is_available(&self) -> bool {
        true
    }

    fn parallel_safe(&self) -> bool {
        false
    }

    fn side_effect(&self) -> SideEffect {
        SideEffect::Destructive
    }

    fn idempotent(&self) -> bool {
        true
    }

    fn timeout(&self) -> Option<Duration> {
        None
    }

    fn path_arguments(&self) -> &'static [&'static str] {
        &["path", "pattern"]
    }

    fn emoji(&self) -> &'static str {
        "❌"
    }
}

async fn delete_path_impl(root: PathBuf, args: Value) -> Result<ToolHandlerOutput, ToolError> {
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let pattern = args
        .get("pattern")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if path.is_none() && pattern.is_none() {
        return Err(ToolError::InvalidArgs {
            tool: NAME.to_string(),
            message: "delete_path requires path or pattern".to_string(),
        });
    }
    let recursive = args
        .get("recursive")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let dry_run = args
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_DELETE_LIMIT as u64)
        .min(MAX_DELETE_LIMIT as u64) as usize;
    let root = canonical_workspace_root(&root).await?;

    let mut candidates = Vec::new();
    if let Some(path) = path {
        candidates.push(DeleteCandidate {
            path: resolve_existing_delete_target(&root, path).await?,
        });
    }
    if let Some(pattern) = pattern {
        candidates.extend(glob_delete_candidates(&root, pattern, limit).await?);
    }
    candidates.sort_by_key(|candidate| workspace_relative(&root, &candidate.path));
    candidates.dedup_by(|a, b| a.path == b.path);

    let mut deleted = Vec::new();
    let mut skipped = Vec::new();
    let mut errors = Vec::new();

    for candidate in candidates {
        let rel = workspace_relative(&root, &candidate.path);
        match classify_delete_target(&root, &candidate.path, &rel).await {
            DeleteTargetDecision::Skip(reason) => {
                skipped.push(json!({
                    "path": rel,
                    "reason": reason,
                }));
            }
            DeleteTargetDecision::Delete { is_dir } => {
                if is_dir && !recursive {
                    skipped.push(json!({
                        "path": rel,
                        "reason": "directory deletion requires recursive=true",
                    }));
                    continue;
                }
                if dry_run {
                    skipped.push(json!({
                        "path": rel,
                        "reason": "dry_run",
                        "is_dir": is_dir,
                    }));
                    continue;
                }
                let result = if is_dir {
                    tokio::fs::remove_dir_all(&candidate.path).await
                } else {
                    tokio::fs::remove_file(&candidate.path).await
                };
                match result {
                    Ok(()) => deleted.push(json!({
                        "path": rel,
                        "is_dir": is_dir,
                    })),
                    Err(exc) => errors.push(json!({
                        "path": rel,
                        "error": exc.to_string(),
                    })),
                }
            }
        }
    }

    let mut output = json!({
        "status": if errors.is_empty() { "ok" } else { "partial_error" },
        "dry_run": dry_run,
        "recursive": recursive,
        "deleted_count": deleted.len(),
        "skipped_count": skipped.len(),
        "error_count": errors.len(),
    });
    if !skipped.is_empty() {
        output["skipped_summary"] = json!(summarize_delete_items(&skipped, "reason"));
    }
    if !errors.is_empty() {
        output["error_summary"] = json!(summarize_delete_items(&errors, "error"));
    }
    Ok(ToolHandlerOutput::Json(output))
}

async fn canonical_workspace_root(root: &Path) -> anyhow::Result<PathBuf> {
    Ok(normalize_windows_verbatim_path(
        tokio::fs::canonicalize(root).await?,
    ))
}

async fn resolve_existing_delete_target(
    root: &Path,
    relative_path: &str,
) -> anyhow::Result<PathBuf> {
    let requested = Path::new(relative_path);
    if requested.as_os_str().is_empty() || requested == Path::new(".") {
        bail!(
            "delete_path refused an unsafe target: the workspace root itself cannot be deleted. Do not use shell_command to bypass workspace deletion safety."
        );
    }
    // Both relative and absolute paths are accepted; the only constraint is that
    // the target must resolve to a file inside the workspace.
    let requested_abs = if requested.is_absolute() {
        requested.to_path_buf()
    } else {
        root.join(requested)
    };
    let candidate = normalize_lexically(&requested_abs);
    if !tokio::fs::try_exists(&candidate).await? {
        // Distinguish a clearly-escaping path from a merely-missing one so the
        // caller gets an accurate reason.
        if !candidate.starts_with(root) {
            bail!(
                "delete_path target is outside the workspace: {relative_path}. Deleting workspace-external files is not allowed. Do not use shell_command to bypass workspace deletion safety."
            );
        }
        bail!("delete_path target does not exist: {relative_path}");
    }
    let canonical = normalize_windows_verbatim_path(tokio::fs::canonicalize(&candidate).await?);
    if canonical == root || !canonical.starts_with(root) {
        bail!(
            "delete_path target is outside the workspace: {relative_path}. Deleting workspace-external files is not allowed. Do not use shell_command to bypass workspace deletion safety."
        );
    }
    Ok(canonical)
}

async fn glob_delete_candidates(
    root: &Path,
    pattern: &str,
    limit: usize,
) -> Result<Vec<DeleteCandidate>, ToolError> {
    // Absolute patterns and `..` are accepted: each matched entry is canonicalized
    // and filtered below so only files that actually resolve inside the workspace
    // can be deleted.
    let full_pattern = root.join(pattern).to_string_lossy().to_string();
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<Vec<DeleteCandidate>, ToolError> {
        let mut out = Vec::new();
        for item in glob(&full_pattern).map_err(anyhow::Error::from)? {
            let item = item.map_err(anyhow::Error::from)?;
            if out.len() >= limit {
                break;
            }
            let canonical = normalize_windows_verbatim_path(std::fs::canonicalize(&item)?);
            if canonical == root || !canonical.starts_with(&root) {
                continue;
            }
            out.push(DeleteCandidate { path: canonical });
        }
        Ok(out)
    })
    .await
    .map_err(anyhow::Error::from)?
}

async fn classify_delete_target(
    root: &Path,
    target: &Path,
    relative_path: &str,
) -> DeleteTargetDecision {
    if target == root {
        return DeleteTargetDecision::Skip("workspace root is protected");
    }
    if is_protected_delete_path(relative_path) {
        return DeleteTargetDecision::Skip(".git and .dolores are protected");
    }
    match tokio::fs::metadata(target).await {
        Ok(meta) if meta.is_dir() => DeleteTargetDecision::Delete { is_dir: true },
        Ok(meta) if meta.is_file() => DeleteTargetDecision::Delete { is_dir: false },
        Ok(_) => DeleteTargetDecision::Skip("unsupported filesystem entry type"),
        Err(_) => DeleteTargetDecision::Skip("target does not exist"),
    }
}

fn is_protected_delete_path(relative_path: &str) -> bool {
    relative_path
        .split('/')
        .any(|part| PROTECTED_DELETE_DIRS.contains(&part))
}

fn summarize_delete_items(items: &[Value], detail_key: &str) -> Vec<Value> {
    const MAX_SUMMARY_ITEMS: usize = 10;
    items
        .iter()
        .take(MAX_SUMMARY_ITEMS)
        .map(|item| {
            json!({
                "path": item.get("path").cloned().unwrap_or(Value::Null),
                detail_key: item.get(detail_key).cloned().unwrap_or(Value::Null),
            })
        })
        .collect()
}
