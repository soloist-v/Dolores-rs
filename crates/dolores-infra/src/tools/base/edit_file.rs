use super::file_mutation::{EditArguments, FileMutationService};
use crate::tools::core::handler::SideEffect;
use crate::tools::{
    Invocation, Tool, ToolError, ToolExecutor, ToolMetadata, ToolOutput, ToolSchema,
};
use async_trait::async_trait;
use serde_json::{Value, json};

pub const NAME: &str = "edit_file";
pub fn make(files: FileMutationService) -> Tool {
    let schema = ToolSchema {
        name: NAME.into(),
        description: "Apply targeted replacements to an existing UTF-8 file (up to 16 MiB). Every old_text must match exactly once in the ORIGINAL file; edits must not overlap. All edits are validated before one atomic write. Combine changes to the same block into one replacement. Use write_file to create or completely rewrite files.".into(),
        parameters: json!({
            "type":"object",
            "properties":{
                "path":{"type":"string", "minLength":1, "description":"File path under the workspace, relative or absolute."},
                "edits": {"type":"array", "minItems":1, "description":"Replacements matched against the original file, never incrementally.", "items": {
                    "type":"object", "properties":{
                        "old_text":{"type":"string", "minLength":1, "description":"Exact original text with enough context to match uniquely."},
                        "new_text":{"type":"string", "description":"Replacement text; empty deletes the matched text."}
                    }, "required":["old_text","new_text"], "additionalProperties":false
                }},
                "expected_hash":{"type":"string", "description":"Optional current content hash precondition."}
            },
            "required":["path", "edits"],
            "additionalProperties":false
        }),
        strict: None,
    };
    let mut metadata = ToolMetadata::new(schema, "base");
    metadata.policy.side_effect = SideEffect::Write;
    metadata.policy.parallel_safe = false;
    metadata.emoji = "🖍";
    Tool::client(metadata, EditFile { files })
}

struct EditFile {
    files: FileMutationService,
}
#[async_trait]
impl ToolExecutor for EditFile {
    async fn execute(&self, args: Value, call: &Invocation) -> Result<ToolOutput, ToolError> {
        let args: EditArguments =
            serde_json::from_value(args).map_err(|error| ToolError::InvalidArgs {
                tool: NAME.into(),
                message: error.to_string(),
            })?;
        Ok(ToolOutput::Json(self.files.edit(args, call).await?))
    }
}
