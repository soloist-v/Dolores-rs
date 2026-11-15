use crate::tools::core::error::ToolError;
use crate::tools::{Invocation, SideEffect, ToolExecutionMode, ToolOutput, ToolSchema};
use async_trait::async_trait;
use rig_core::message::ToolResultContent;
use serde::Deserialize;
use serde_json::{Value, json};

pub const NAME: &str = "new_context";
const MAX_SUMMARY_CHARS: usize = 30_000;

pub fn create_new_context_tool() -> crate::tools::Tool {
    (NewContext).into_tool()
}

struct NewContext;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewContextArgs {
    summary: String,
}

impl NewContext {
    pub(crate) fn into_tool(self) -> crate::tools::Tool {
        let schema = ToolSchema {
            name: NAME.to_string(),
            description: "Start a fresh model context for the current task using a self-contained continuation summary. The runtime exposes this tool only after the current context reaches its configured soft limit. Its presence means you must pause unfinished work and call it alone, before doing further work. Assume the fresh context will retain the system instructions and this summary, but the preceding conversation will not be loaded into the model context. Include the current objective, completed work and affected artifacts, key decisions, unresolved problems or blockers, important constraints and user preferences, exact references needed to continue, and the next concrete actions. The new context is activated after the current model turn and its tool result have both been recorded; the same task then resumes in a fresh context epoch using the summary."
                .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "summary": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": MAX_SUMMARY_CHARS,
                        "description": "A self-contained continuation checkpoint for the fresh context. Assume the preceding conversation will not be loaded into the model context."
                    }
                },
                "required": ["summary"],
                "additionalProperties": false
            }),
            strict: Some(true),
        };
        let mut metadata = crate::tools::ToolMetadata::new(schema, "context");
        metadata.policy.side_effect = SideEffect::Write;
        metadata.policy.mode = ToolExecutionMode::Barrier;
        metadata.emoji = "↻";
        crate::tools::Tool::client(metadata, self)
    }
}

#[async_trait]
impl crate::tools::ToolExecutor for NewContext {
    async fn execute(&self, arguments: Value, _ctx: &Invocation) -> Result<ToolOutput, ToolError> {
        let args: NewContextArgs =
            serde_json::from_value(arguments).map_err(|error| ToolError::InvalidArgs {
                tool: NAME.to_string(),
                message: error.to_string(),
            })?;
        let summary = args.summary.trim();
        if summary.is_empty() {
            return Err(ToolError::InvalidArgs {
                tool: NAME.to_string(),
                message: "summary must not be empty".to_string(),
            });
        }
        if summary.chars().count() > MAX_SUMMARY_CHARS {
            return Err(ToolError::InvalidArgs {
                tool: NAME.to_string(),
                message: format!("summary must be at most {MAX_SUMMARY_CHARS} characters"),
            });
        }

        Ok(ToolOutput::NewContext {
            result: ToolResultContent::text(
                "New context accepted. The current task will continue in a fresh context epoch.",
            ),
            summary: summary.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn returns_a_deferred_new_context_request() {
        let output = create_new_context_tool()
            .execute(
                json!({"summary": "  Continue from the completed migration.  "}),
                &Invocation::for_tool(NAME),
            )
            .await
            .unwrap();

        assert_eq!(
            output.new_context_summary(),
            Some("Continue from the completed migration.")
        );

        // Invocation records from previous builds remain readable after renaming.
        let legacy = json!({
            "ContextReset": {
                "result": ToolResultContent::text("previous result"),
                "summary": "Continue from the completed migration."
            }
        });
        let restored: ToolOutput = serde_json::from_value(legacy).unwrap();
        assert_eq!(restored.new_context_summary(), output.new_context_summary());
        let persisted = serde_json::to_value(restored).unwrap();
        assert!(persisted.get("NewContext").is_some());
        assert!(persisted.get("ContextReset").is_none());
    }
}
