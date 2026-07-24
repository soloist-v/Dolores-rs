use super::utils::{
    check_expected_hash, optional_bool_arg, required_string_arg, validate_optional_string_arg,
};
use crate::tools::core::error::ToolError;
use crate::tools::core::handler::{SideEffect, ToolHandler, ToolSchema};
use crate::tools::core::resolve_under_workspace_no_create_async;
use crate::tools::{ToolHandlerOutput, ToolInvocationContext};
use crate::utils::text::stable_text_hash;
use anyhow::{anyhow, bail};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const PREVIEW_CHARS: usize = 240;
struct PatchOp {
    old_string: String,
    new_string: String,
    replace_all: bool,
}
pub const NAME: &'static str = "patch_file";
pub fn make(root: impl AsRef<Path>) -> Box<dyn ToolHandler> {
    Box::new(PatchFile {
        root: root.as_ref().to_path_buf(),
    })
}

pub struct PatchFile {
    root: PathBuf,
}

#[async_trait]
impl ToolHandler for PatchFile {
    fn name(&self) -> &str {
        NAME
    }

    fn aliases(&self) -> &'static [&'static str] {
        &[]
    }

    fn toolset(&self) -> &'static str {
        "base"
    }

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: NAME.to_string(),
            description: "Apply multiple exact text replacements to a UTF-8 file. Prefer this for multi-location edits instead of rewriting the whole file.".to_string(),
            parameters: json!({
                "path": "string -- file path; relative paths resolve from the workspace, absolute paths are allowed as long as they stay inside the workspace",
                "patches": "array -- each item has old_string, new_string, and optional replace_all",
                "expected_hash": "string optional -- require the current file hash before patching"
            }),
            strict: None,
        }
    }

    async fn execute(
        &self,
        args: Value,
        _ctx: &ToolInvocationContext,
    ) -> Result<ToolHandlerOutput, ToolError> {
        Ok(ToolHandlerOutput::Json(
            patch_file_impl(self.root.clone(), args).await?,
        ))
    }

    fn side_effect(&self) -> SideEffect {
        SideEffect::Write
    }

    fn idempotent(&self) -> bool {
        true
    }

    fn path_arguments(&self) -> &'static [&'static str] {
        &["path"]
    }

    fn emoji(&self) -> &'static str {
        "🩹"
    }
}

async fn patch_file_impl(root: PathBuf, args: Value) -> anyhow::Result<Value> {
    let rel = required_string_arg(&args, "path")?;
    if rel.trim().is_empty() {
        return Err(anyhow!("path must not be empty"));
    }
    validate_optional_string_arg(&args, "expected_hash")?;
    let patches = parse_patch_ops(args.get("patches"))?;
    if patches.is_empty() {
        return Ok(json!({"error": "patches must contain at least one replacement"}));
    }
    let path = resolve_under_workspace_no_create_async(&root, rel).await?;
    if !tokio::fs::try_exists(&path).await? {
        return Ok(json!({"error": format!("File not found: {rel}")}));
    }
    let content = tokio::fs::read_to_string(&path).await?;
    if let Some(err) = check_expected_hash(&content, args.get("expected_hash")) {
        return Ok(err);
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
            if !item.is_object() {
                return Err(anyhow!("patch {idx} must be an object"));
            }
            let old_string = required_string_arg(item, "old_string")
                .map_err(|_| anyhow!("patch {idx}.old_string is required and must be a string"))?
                .to_string();
            let new_string = required_string_arg(item, "new_string")
                .map_err(|_| anyhow!("patch {idx}.new_string is required and must be a string"))?
                .to_string();
            let replace_all = optional_bool_arg(item, "replace_all", false)
                .map_err(|_| anyhow!("patch {idx}.replace_all must be a boolean"))?;
            Ok(PatchOp {
                old_string,
                new_string,
                replace_all,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn failed_patch_does_not_create_parent_directories() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("missing").join("nested");
        let result = patch_file_impl(
            root.path().to_path_buf(),
            json!({
                "path": "missing/nested/file.txt",
                "patches": [{"old_string": "before", "new_string": "after"}]
            }),
        )
        .await
        .unwrap();

        assert!(result["error"].as_str().unwrap().contains("File not found"));
        assert!(!parent.exists());
    }

    #[test]
    fn patch_requires_declared_argument_types() {
        for (patches, expected) in [
            (
                json!([{"new_string": "after"}]),
                "patch 0.old_string is required and must be a string",
            ),
            (
                json!([{"old_string": "before"}]),
                "patch 0.new_string is required and must be a string",
            ),
            (
                json!([{
                    "old_string": "before",
                    "new_string": "after",
                    "replace_all": "yes"
                }]),
                "patch 0.replace_all must be a boolean",
            ),
        ] {
            let error = parse_patch_ops(Some(&patches)).err().unwrap();
            assert_eq!(error.to_string(), expected);
        }
    }

    #[tokio::test]
    async fn patch_rejects_non_string_expected_hash_before_resolving_path() {
        let root = tempfile::tempdir().unwrap();
        let error = patch_file_impl(
            root.path().to_path_buf(),
            json!({
                "path": "missing/nested/file.txt",
                "patches": [{"old_string": "before", "new_string": "after"}],
                "expected_hash": 42
            }),
        )
        .await
        .unwrap_err();

        assert_eq!(error.to_string(), "expected_hash must be a string");
        assert!(!root.path().join("missing").exists());
    }
}
