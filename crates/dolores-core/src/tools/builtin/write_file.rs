use crate::tools::builtin::utils::{check_expected_hash, expected_hash_is_missing};
use crate::tools::utils::resolve_under_workspace_async;
use crate::tools::ToolSpec;
use crate::utils::text::stable_text_hash;
use anyhow::anyhow;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
pub(crate) const NAME: &'static str = "write_file";
pub(crate) fn make(root: impl AsRef<Path>) -> ToolSpec {
    let root = root.as_ref();
    let root = root.to_path_buf();
    ToolSpec::new(
        NAME,
        "Write a UTF-8 text file under the workspace. Prefer edit_file or patch_file for modifying existing large files.",
        json!({
            "path": "string -- file path; relative paths resolve from the workspace, absolute paths are allowed as long as they stay inside the workspace",
            "content": "string -- file content",
            "overwrite": "boolean optional -- allow replacing an existing file, default true",
            "expected_hash": "string optional -- require the current file hash before overwriting; use '.missing' to require that the file does not exist before creating"
        }),
        move |args: Value| write_file_impl(root.clone(), args),
    )
}

async fn write_file_impl(root: PathBuf, args: Value) -> anyhow::Result<Value> {
    let rel = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("path is required"))?;
    let content = args.get("content").and_then(Value::as_str).unwrap_or("");
    let overwrite = args
        .get("overwrite")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let path = resolve_under_workspace_async(&root, rel).await?;
    if tokio::fs::try_exists(&path).await? {
        if !overwrite {
            return Ok(json!({"error": format!("File already exists: {rel}"), "path": rel}));
        }
        if expected_hash_is_missing(args.get("expected_hash")) {
            return Ok(json!({
                "error": "expected_hash was .missing but file already exists",
                "path": rel,
            }));
        }
        let existing = tokio::fs::read_to_string(&path).await?;
        if let Some(err) = check_expected_hash(&existing, args.get("expected_hash")) {
            return Ok(err);
        }
    } else if args.get("expected_hash").is_some()
        && !expected_hash_is_missing(args.get("expected_hash"))
    {
        return Ok(
            json!({"error": "expected_hash was provided but file does not exist", "path": rel}),
        );
    }
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&path, content).await?;
    Ok(json!({
        "path": rel,
        "chars": content.chars().count(),
        "bytes": content.len(),
        "content_hash": stable_text_hash(content),
        "status": "written",
    }))
}
