use super::utils::check_expected_hash;
use crate::tools::utils::resolve_under_workspace_async;
use crate::tools::ToolSpec;
use crate::utils::text::stable_text_hash;
use anyhow::{anyhow, bail};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const PREVIEW_CHARS: usize = 240;
struct PatchOp {
    old_string: String,
    new_string: String,
    replace_all: bool,
}
pub(crate) const NAME: &'static str = "patch_file";
pub(crate) fn make(root: impl AsRef<Path>) -> ToolSpec {
    let root = root.as_ref();
    let root = root.to_path_buf();
    ToolSpec::new(
        NAME,
        "Apply multiple exact text replacements to a UTF-8 file. Prefer this for multi-location edits instead of rewriting the whole file.",
        json!({
            "path": "string -- file path; relative paths resolve from the workspace, absolute paths are allowed as long as they stay inside the workspace",
            "patches": "array -- each item has old_string, new_string, and optional replace_all",
            "expected_hash": "string optional -- require the current file hash before patching"
        }),
        move |args: Value| patch_file_impl(root.clone(), args),
    )
}

async fn patch_file_impl(root: PathBuf, args: Value) -> anyhow::Result<Value> {
    let rel = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("path is required"))?;
    let path = resolve_under_workspace_async(&root, rel).await?;
    if !tokio::fs::try_exists(&path).await? {
        return Ok(json!({"error": format!("File not found: {rel}")}));
    }
    let content = tokio::fs::read_to_string(&path).await?;
    if let Some(err) = check_expected_hash(&content, args.get("expected_hash")) {
        return Ok(err);
    }
    let patches = parse_patch_ops(args.get("patches"))?;
    if patches.is_empty() {
        return Ok(json!({"error": "patches must contain at least one replacement"}));
    }
    let mut updated = content.clone();
    let mut applied = Vec::new();
    for (idx, patch) in patches.iter().enumerate() {
        if patch.old_string.is_empty() {
            return Ok(json!({"error": "old_string must not be empty", "patch_index": idx}));
        }
        if patch.old_string == patch.new_string {
            return Ok(
                json!({"error": "old_string and new_string are identical", "patch_index": idx}),
            );
        }
        let count = updated.matches(&patch.old_string).count();
        if count == 0 {
            return Ok(json!({
                "error": format!("old_string not found in {rel}."),
                "patch_index": idx,
                "old_string_preview": patch.old_string.chars().take(PREVIEW_CHARS).collect::<String>(),
            }));
        }
        if count > 1 && !patch.replace_all {
            return Ok(json!({
                "error": format!("Found {count} matches for patch {idx}. Set replace_all=true or provide more context."),
                "patch_index": idx,
                "matches": count,
            }));
        }
        updated = if patch.replace_all {
            updated.replace(&patch.old_string, &patch.new_string)
        } else {
            updated.replacen(&patch.old_string, &patch.new_string, 1)
        };
        applied.push(json!({
            "patch_index": idx,
            "replacements": if patch.replace_all { count } else { 1 },
        }));
    }
    tokio::fs::write(&path, &updated).await?;
    Ok(json!({
        "path": rel,
        "status": "patched",
        "patches": applied,
        "chars": updated.chars().count(),
        "bytes": updated.len(),
        "old_hash": stable_text_hash(&content),
        "content_hash": stable_text_hash(&updated),
    }))
}

fn parse_patch_ops(value: Option<&Value>) -> anyhow::Result<Vec<PatchOp>> {
    let Some(Value::Array(items)) = value else {
        bail!("patches must be an array");
    };
    items
        .iter()
        .enumerate()
        .map(|(idx, item)| {
            let obj = item
                .as_object()
                .ok_or_else(|| anyhow!("patch {idx} must be an object"))?;
            let old_string = obj
                .get("old_string")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("patch {idx}.old_string is required"))?
                .to_string();
            let new_string = obj
                .get("new_string")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let replace_all = obj
                .get("replace_all")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Ok(PatchOp {
                old_string,
                new_string,
                replace_all,
            })
        })
        .collect()
}
