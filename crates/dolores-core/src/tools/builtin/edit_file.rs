use super::utils::check_expected_hash;
use crate::tools::utils::resolve_under_workspace_async;
use crate::tools::ToolSpec;
use crate::utils::text::stable_text_hash;
use anyhow::anyhow;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub(crate) const NAME: &'static str = "edit_file";
pub(crate) fn make(root: impl AsRef<Path>) -> ToolSpec {
    let root = root.as_ref();
    let root = root.to_path_buf();
    ToolSpec::new(
        NAME,
        "Edit a UTF-8 text file by replacing old_string with new_string.",
        json!({
            "path": "string -- file path; relative paths resolve from the workspace, absolute paths are allowed as long as they stay inside the workspace",
            "old_string": "string -- text to replace; empty creates missing file",
            "new_string": "string -- replacement text",
            "replace_all": "boolean optional -- replace all matches",
            "expected_hash": "string optional -- require the current file hash before editing"
        }),
        move |args: Value| edit_file_impl(root.clone(), args),
    )
}

async fn edit_file_impl(root: PathBuf, args: Value) -> anyhow::Result<Value> {
    let rel = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("path is required"))?;
    let old = args.get("old_string").and_then(Value::as_str).unwrap_or("");
    let new = args.get("new_string").and_then(Value::as_str).unwrap_or("");
    let replace_all = args
        .get("replace_all")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let path = resolve_under_workspace_async(&root, rel).await?;
    if !tokio::fs::try_exists(&path).await? {
        if old.is_empty() {
            if let Some(parent) = path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            tokio::fs::write(&path, new).await?;
            return Ok(json!({
                "path": rel,
                "status": "created",
                "chars": new.chars().count(),
                "bytes": new.len(),
                "content_hash": stable_text_hash(new),
            }));
        }
        return Ok(json!({"error": format!("File not found: {rel}")}));
    }
    if old.is_empty() {
        return Ok(json!({"error": "old_string is empty but file already exists."}));
    }
    if old == new {
        return Ok(json!({"error": "old_string and new_string are identical."}));
    }
    let content = tokio::fs::read_to_string(&path).await?;
    if let Some(err) = check_expected_hash(&content, args.get("expected_hash")) {
        return Ok(err);
    }
    let count = content.matches(old).count();
    if count == 0 {
        return Ok(
            json!({"error": format!("old_string not found in {rel}."), "old_string_preview": old.chars().take(200).collect::<String>()}),
        );
    }
    if count > 1 && !replace_all {
        return Ok(
            json!({"error": format!("Found {count} matches of old_string in {rel}. Set replace_all=true to replace all, or provide more context to uniquely identify one."), "matches": count}),
        );
    }
    let updated = if replace_all {
        content.replace(old, new)
    } else {
        content.replacen(old, new, 1)
    };
    tokio::fs::write(&path, &updated).await?;
    Ok(json!({
        "path": rel,
        "status": "edited",
        "replacements": if replace_all { count } else { 1 },
        "chars": updated.chars().count(),
        "bytes": updated.len(),
        "old_hash": stable_text_hash(&content),
        "content_hash": stable_text_hash(&updated),
    }))
}
