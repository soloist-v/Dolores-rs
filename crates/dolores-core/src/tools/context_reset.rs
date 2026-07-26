use crate::tools::core::error::ToolError;
use crate::tools::{
    SideEffect, ToolExecutionMode, ToolHandler, ToolHandlerOutput, ToolInvocationContext,
    ToolSchema,
};
use async_trait::async_trait;
use rig_core::message::ToolResultContent;
use serde::Deserialize;
use serde_json::{Value, json};

pub const NAME: &str = "reset_context";
const MAX_SUMMARY_CHARS: usize = 30_000;

pub fn create_reset_context_tool() -> Box<dyn ToolHandler> {
    Box::new(ResetContext)
}

struct ResetContext;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResetContextArgs {
    summary: String,
}

#[async_trait]
impl ToolHandler for ResetContext {
    fn name(&self) -> &str {
        NAME
    }

    fn toolset(&self) -> &'static str {
        "context"
    }

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: NAME.to_string(),
            description: "The runtime exposes this tool only after the current context reaches its configured soft limit. Its presence means you must pause unfinished work and call it alone, before doing further work, with a self-contained continuation summary. Assume the fresh context will retain the system instructions and this summary, but the preceding conversation will not be loaded into the model context. Include the current objective, completed work and affected artifacts, key decisions, unresolved problems or blockers, important constraints and user preferences, exact references needed to continue, and the next concrete actions. The reset is applied after the current model turn and its tool result have both been recorded; execution then resumes in a fresh context epoch using the summary."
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
        }
    }

    async fn execute(
        &self,
        arguments: Value,
        _ctx: &ToolInvocationContext,
    ) -> Result<ToolHandlerOutput, ToolError> {
        let args: ResetContextArgs =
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

        Ok(ToolHandlerOutput::ContextReset {
            result: ToolResultContent::text(
                "Context reset accepted. The handoff will continue in a fresh context epoch.",
            ),
            summary: summary.to_string(),
        })
    }

    fn side_effect(&self) -> SideEffect {
        SideEffect::Write
    }

    fn execution_mode(&self) -> ToolExecutionMode {
        ToolExecutionMode::Barrier
    }

    fn emoji(&self) -> &'static str {
        "↻"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn returns_a_deferred_context_reset_request() {
        let output = create_reset_context_tool()
            .execute(
                json!({"summary": "  Continue from the completed migration.  "}),
                &ToolInvocationContext::for_tool(NAME),
            )
            .await
            .unwrap();

        assert_eq!(
            output.context_reset_summary(),
            Some("Continue from the completed migration.")
        );
    }
}
