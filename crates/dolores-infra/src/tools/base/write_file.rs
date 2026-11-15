use super::file_mutation::{FileMutationService, WriteArguments};
use crate::tools::core::handler::SideEffect;
use crate::tools::{
    Invocation, Tool, ToolError, ToolExecutor, ToolMetadata, ToolOutput, ToolSchema,
};
use async_trait::async_trait;
use serde_json::{Value, json};

pub const NAME: &str = "write_file";
pub fn make(files: FileMutationService) -> Tool {
    let schema = ToolSchema {
        name: NAME.into(),
        description: "Create a UTF-8 file or completely rewrite one (up to 16 MiB). Use edit_file for targeted replacements in an existing file.".into(),
        parameters: json!({
            "type":"object",
            "properties":{
                "path":{"type":"string", "minLength":1, "description":"File path under the workspace, relative or absolute."},
                "content": {"type":"string", "description":"Complete file content, up to 16 MiB."},
                "overwrite": {"type":"boolean", "default":true, "description":"Allow replacing an existing file."},
                "expected_hash":{"type":"string", "description":"Optional current content hash precondition; '.missing' requires a missing file."}
            },
            "required":["path", "content"],
            "additionalProperties":false
        }),
        strict: None,
    };
    let mut metadata = ToolMetadata::new(schema, "base");
    metadata.policy.side_effect = SideEffect::Write;
    metadata.policy.parallel_safe = false;
    metadata.emoji = "✍";
    Tool::client(metadata, WriteFile { files })
}

struct WriteFile {
    files: FileMutationService,
}
#[async_trait]
impl ToolExecutor for WriteFile {
    async fn execute(&self, args: Value, call: &Invocation) -> Result<ToolOutput, ToolError> {
        let args: WriteArguments =
            serde_json::from_value(args).map_err(|error| ToolError::InvalidArgs {
                tool: NAME.into(),
                message: error.to_string(),
            })?;
        Ok(ToolOutput::Json(self.files.write(args, call).await?))
    }
}
