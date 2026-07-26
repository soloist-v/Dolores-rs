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
            description: "Request a fresh context epoch using a self-contained handoff summary. This tool is available only after the runtime reports that the current context is nearly full. Call it alone, after capturing the current objective, completed work, decisions, constraints, blockers, next actions, and critical references. The reset is applied only after the current tool call and result have been persisted."
                .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "summary": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": MAX_SUMMARY_CHARS,
                        "description": "A self-contained handoff summary for continuing the unfinished task in a fresh context epoch."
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

    fn execution_mode(&self) -> ToolExecutionMode {
        ToolExecutionMode::Barrier
    }

    fn side_effect(&self) -> SideEffect {
        SideEffect::Write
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
