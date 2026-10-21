use super::utils::{
    check_expected_hash, expected_hash_is_missing, optional_bool_arg, required_string_arg,
    validate_optional_string_arg,
};
use crate::tools::core::error::ToolError;
use crate::tools::core::handler::{SideEffect, ToolHandler, ToolSchema};
use crate::tools::core::resolve_under_workspace_no_create_async;
use crate::tools::{ToolHandlerOutput, ToolInvocationContext};
use crate::utils::text::stable_text_hash;
use async_trait::async_trait;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const NAME: &'static str = "edit_file";
pub fn make(root: impl AsRef<Path>) -> Box<dyn ToolHandler> {
    let root = root.as_ref();
    let root = root.to_path_buf();
    Box::new(EditFile { root })
}

pub struct EditFile {
    root: PathBuf,
}

#[async_trait]
impl ToolHandler for EditFile {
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
            description: "Edit a UTF-8 text file by replacing old_string with new_string."
                .to_string(),
            parameters: json!({
                "path": "string -- file path; relative paths resolve from the workspace, absolute paths are allowed as long as they stay inside the workspace",
                "old_string": "string -- text to replace; empty creates missing file",
                "new_string": "string -- replacement text",
                "replace_all": "boolean optional -- replace all matches",
                "expected_hash": "string optional -- require the current file hash before editing"
            }),
            strict: None,
        }
    }

    async fn execute(
        &self,
        args: Value,
        _ctx: &ToolInvocationContext,
    ) -> Result<ToolHandlerOutput, ToolError> {
        edit_file_impl(self.root.clone(), args).await
    }

    fn is_available(&self) -> bool {
        true
    }

    fn parallel_safe(&self) -> bool {
        false
    }

    fn side_effect(&self) -> SideEffect {
        SideEffect::Write
    }

    fn idempotent(&self) -> bool {
        true
    }

    fn timeout(&self) -> Option<Duration> {
        None
    }

    fn path_arguments(&self) -> &'static [&'static str] {
        &["path"]
    }

    fn emoji(&self) -> &'static str {
        "🖍"
    }
}

async fn edit_file_impl(root: PathBuf, args: Value) -> Result<ToolHandlerOutput, ToolError> {
    let rel = required_string_arg(&args, "path")?;
    if rel.trim().is_empty() {
        return Err(ToolError::InvalidArgs {
            tool: NAME.to_string(),
            message: "path must not be empty".to_string(),
        });
    }
    let old = required_string_arg(&args, "old_string")?;
    let new = required_string_arg(&args, "new_string")?;
    let replace_all = optional_bool_arg(&args, "replace_all", false)?;
    validate_optional_string_arg(&args, "expected_hash")?;
    let path = resolve_under_workspace_no_create_async(&root, rel).await?;
    if !tokio::fs::try_exists(&path).await? {
        if old.is_empty() {
            if args.get("expected_hash").is_some()
                && !expected_hash_is_missing(args.get("expected_hash"))
            {
                return Ok(ToolHandlerOutput::Json(json!({
                    "error": "expected_hash was provided but file does not exist",
                    "path": rel,
                })));
            }
            if let Some(parent) = path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            tokio::fs::write(&path, new).await?;
            return Ok(ToolHandlerOutput::Json(json!({
                "path": rel,
                "status": "created",
                "chars": new.chars().count(),
                "bytes": new.len(),
                "content_hash": stable_text_hash(new),
            })));
        }
        return Ok(ToolHandlerOutput::Json(
            json!({"error": format!("File not found: {rel}")}),
        ));
    }
    if old.is_empty() {
        return Ok(ToolHandlerOutput::Json(
            json!({"error": "old_string is empty but file already exists."}),
        ));
    }
    if old == new {
        return Ok(ToolHandlerOutput::Json(
            json!({"error": "old_string and new_string are identical."}),
        ));
    }
    let content = tokio::fs::read_to_string(&path).await?;
    if let Some(err) = check_expected_hash(&content, args.get("expected_hash")) {
        return Ok(ToolHandlerOutput::Json(err));
    }
    let count = content.matches(old).count();
    if count == 0 {
        return Ok(ToolHandlerOutput::Json(
            json!({"error": format!("old_string not found in {rel}."), "old_string_preview": old.chars().take(200).collect::<String>()}),
        ));
    }
    if count > 1 && !replace_all {
        return Ok(ToolHandlerOutput::Json(
            json!({"error": format!("Found {count} matches of old_string in {rel}. Set replace_all=true to replace all, or provide more context to uniquely identify one."), "matches": count}),
        ));
    }
    let updated = if replace_all {
        content.replace(old, new)
    } else {
        content.replacen(old, new, 1)
    };
    tokio::fs::write(&path, &updated).await?;
    Ok(ToolHandlerOutput::Json(json!({
        "path": rel,
        "status": "edited",
        "replacements": if replace_all { count } else { 1 },
        "chars": updated.chars().count(),
        "bytes": updated.len(),
        "old_hash": stable_text_hash(&content),
        "content_hash": stable_text_hash(&updated),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json_output(output: ToolHandlerOutput) -> Value {
        match output {
            ToolHandlerOutput::Json(value) => value,
            other => panic!("expected JSON tool output, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn failed_edit_does_not_create_parent_directories() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("missing").join("nested");
        let result = edit_file_impl(
            root.path().to_path_buf(),
            json!({
                "path": "missing/nested/file.txt",
                "old_string": "before",
                "new_string": "after"
            }),
        )
        .await
        .unwrap();
        let result = json_output(result);

        assert!(result["error"].as_str().unwrap().contains("File not found"));
        assert!(!parent.exists());
    }

    #[tokio::test]
    async fn edit_requires_declared_argument_types() {
        let root = tempfile::tempdir().unwrap();
        for (args, expected) in [
            (
                json!({"path": "file.txt", "new_string": "after"}),
                "old_string is required and must be a string",
            ),
            (
                json!({"path": "file.txt", "old_string": "before"}),
                "new_string is required and must be a string",
            ),
            (
                json!({
                    "path": "file.txt",
                    "old_string": "before",
                    "new_string": "after",
                    "replace_all": "yes"
                }),
                "replace_all must be a boolean",
            ),
            (
                json!({
                    "path": "file.txt",
                    "old_string": "before",
                    "new_string": "after",
                    "expected_hash": 42
                }),
                "expected_hash must be a string",
            ),
        ] {
            let error = edit_file_impl(root.path().to_path_buf(), args)
                .await
                .unwrap_err();
            assert_eq!(error.to_string(), expected);
        }
    }

    #[tokio::test]
    async fn creation_honors_expected_hash_semantics() {
        let root = tempfile::tempdir().unwrap();
        let rejected = edit_file_impl(
            root.path().to_path_buf(),
            json!({
                "path": "rejected/file.txt",
                "old_string": "",
                "new_string": "content",
                "expected_hash": "stale-hash"
            }),
        )
        .await
        .unwrap();
        let rejected = json_output(rejected);
        assert_eq!(
            rejected["error"],
            "expected_hash was provided but file does not exist"
        );
        assert!(!root.path().join("rejected").exists());

        let created = edit_file_impl(
            root.path().to_path_buf(),
            json!({
                "path": "created/file.txt",
                "old_string": "",
                "new_string": "content",
                "expected_hash": ".missing"
            }),
        )
        .await
        .unwrap();
        let _created = json_output(created);
        assert_eq!(
            tokio::fs::read_to_string(root.path().join("created/file.txt"))
                .await
                .unwrap(),
            "content"
        );
    }
}
