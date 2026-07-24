mod executor;
mod matcher;
mod parser;

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::tools::base::utils::required_string_arg;
use crate::tools::core::error::ToolError;
use crate::tools::core::handler::{SideEffect, ToolHandler, ToolSchema};
use crate::tools::{ToolHandlerOutput, ToolInvocationContext};

const MAX_PATCH_BYTES: usize = 4 * 1024 * 1024;
const MAX_FILE_HUNKS: usize = 256;
pub const NAME: &str = "apply_patch";

pub fn make(root: impl AsRef<Path>) -> Box<dyn ToolHandler> {
    Box::new(ApplyPatch {
        root: root.as_ref().to_path_buf(),
    })
}

pub struct ApplyPatch {
    root: PathBuf,
}

#[async_trait]
impl ToolHandler for ApplyPatch {
    fn name(&self) -> &str {
        NAME
    }

    fn toolset(&self) -> &'static str {
        "base"
    }

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: NAME.to_string(),
            description: "Apply a structured multi-file patch inside the workspace. Supports adding, updating, moving, and deleting UTF-8 files. The patch must start with '*** Begin Patch' and end with '*** End Patch'.".to_string(),
            parameters: json!({
                "patch": "string -- patch body using '*** Add File:', '*** Update File:', optional '*** Move to:', and '*** Delete File:' hunks; update lines start with space, '+', or '-'"
            }),
            strict: None,
        }
    }

    async fn execute(
        &self,
        args: Value,
        _ctx: &ToolInvocationContext,
    ) -> Result<ToolHandlerOutput, ToolError> {
        let patch = required_string_arg(&args, "patch")?;
        if patch.len() > MAX_PATCH_BYTES {
            return Err(ToolError::InvalidArgs {
                tool: NAME.to_string(),
                message: format!("patch exceeds the {MAX_PATCH_BYTES}-byte limit"),
            });
        }
        let hunks = parser::parse_patch(patch).map_err(|error| ToolError::InvalidArgs {
            tool: NAME.to_string(),
            message: error.to_string(),
        })?;
        if hunks.len() > MAX_FILE_HUNKS {
            return Err(ToolError::InvalidArgs {
                tool: NAME.to_string(),
                message: format!("patch exceeds the {MAX_FILE_HUNKS}-hunk limit"),
            });
        }
        let output = executor::execute_patch(&self.root, &hunks)
            .await
            .map_err(|error| ToolError::ExecutionFailed {
                tool: NAME.to_string(),
                message: error.to_string(),
            })?;
        Ok(ToolHandlerOutput::Json(output))
    }

    fn parallel_safe(&self) -> bool {
        false
    }

    fn side_effect(&self) -> SideEffect {
        SideEffect::Destructive
    }

    fn idempotent(&self) -> bool {
        false
    }

    fn emoji(&self) -> &'static str {
        "🩹"
    }

    fn examples(&self) -> Vec<String> {
        vec![json!({
            "patch": "*** Begin Patch\n*** Update File: src/main.rs\n@@\n-fn old() {}\n+fn new() {}\n*** End Patch"
        })
        .to_string()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rejects_non_string_patch_arguments() {
        let root = tempfile::tempdir().unwrap();
        let tool = ApplyPatch {
            root: root.path().to_path_buf(),
        };
        let error = tool
            .execute(json!({"patch": 42}), &ToolInvocationContext::for_tool(NAME))
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "patch is required and must be a string");
    }
}
