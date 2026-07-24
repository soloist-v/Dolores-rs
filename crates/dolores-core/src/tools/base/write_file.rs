use crate::tools::base::utils::{
    check_expected_hash, expected_hash_is_missing, optional_bool_arg, required_string_arg,
    validate_optional_string_arg,
};
use crate::tools::core::error::ToolError;
use crate::tools::core::handler::{SideEffect, ToolHandler, ToolSchema};
use crate::tools::core::resolve_under_workspace_no_create_async;
use crate::tools::{ToolHandlerOutput, ToolInvocationContext};
use crate::utils::text::stable_text_hash;
use anyhow::anyhow;
use async_trait::async_trait;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub const NAME: &'static str = "write_file";
pub fn make(root: impl AsRef<Path>) -> Box<dyn ToolHandler> {
    Box::new(WriteFile {
        root: root.as_ref().to_path_buf(),
    })
}

pub struct WriteFile {
    root: PathBuf,
}

#[async_trait]
impl ToolHandler for WriteFile {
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
            description: "Write a UTF-8 text file under the workspace. Prefer edit_file for one exact replacement or apply_patch for structured multi-file changes.".to_string(),
            parameters: json!({
                "path": "string -- file path; relative paths resolve from the workspace, absolute paths are allowed as long as they stay inside the workspace",
                "content": "string -- file content",
                "overwrite": "boolean optional -- allow replacing an existing file, default true",
                "expected_hash": "string optional -- require the current file hash before overwriting; use '.missing' to require that the file does not exist before creating"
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
            write_file_impl(self.root.clone(), args).await?,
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
        "✍"
    }
}

async fn write_file_impl(root: PathBuf, args: Value) -> anyhow::Result<Value> {
    let rel = required_string_arg(&args, "path")?;
    if rel.trim().is_empty() {
        return Err(anyhow!("path must not be empty"));
    }
    let content = required_string_arg(&args, "content")?;
    let overwrite = optional_bool_arg(&args, "overwrite", true)?;
    validate_optional_string_arg(&args, "expected_hash")?;
    let path = resolve_under_workspace_no_create_async(&root, rel).await?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rejected_write_does_not_create_parent_directories() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("missing").join("nested");
        let result = write_file_impl(
            root.path().to_path_buf(),
            json!({
                "path": "missing/nested/file.txt",
                "content": "content",
                "expected_hash": "stale-hash"
            }),
        )
        .await
        .unwrap();

        assert_eq!(
            result["error"],
            "expected_hash was provided but file does not exist"
        );
        assert!(!parent.exists());
    }

    #[tokio::test]
    async fn write_requires_declared_argument_types() {
        let root = tempfile::tempdir().unwrap();
        for (args, expected) in [
            (
                json!({"path": "file.txt"}),
                "content is required and must be a string",
            ),
            (
                json!({"path": "file.txt", "content": "value", "overwrite": "false"}),
                "overwrite must be a boolean",
            ),
            (
                json!({"path": "file.txt", "content": "value", "expected_hash": 42}),
                "expected_hash must be a string",
            ),
        ] {
            let error = write_file_impl(root.path().to_path_buf(), args)
                .await
                .unwrap_err();
            assert_eq!(error.to_string(), expected);
        }
        assert!(!root.path().join("file.txt").exists());
    }

    #[tokio::test]
    async fn expected_hash_guards_creation_and_overwrite() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("nested/file.txt");
        let created = write_file_impl(
            root.path().to_path_buf(),
            json!({
                "path": "nested/file.txt",
                "content": "before",
                "expected_hash": ".missing"
            }),
        )
        .await
        .unwrap();
        assert_eq!(created["status"], "written");

        let rejected = write_file_impl(
            root.path().to_path_buf(),
            json!({
                "path": "nested/file.txt",
                "content": "after",
                "expected_hash": ".missing"
            }),
        )
        .await
        .unwrap();
        assert_eq!(
            rejected["error"],
            "expected_hash was .missing but file already exists"
        );
        assert_eq!(tokio::fs::read_to_string(&path).await.unwrap(), "before");

        let overwritten = write_file_impl(
            root.path().to_path_buf(),
            json!({
                "path": "nested/file.txt",
                "content": "after",
                "expected_hash": stable_text_hash("before")
            }),
        )
        .await
        .unwrap();
        assert_eq!(overwritten["status"], "written");
        assert_eq!(tokio::fs::read_to_string(path).await.unwrap(), "after");
    }
}
