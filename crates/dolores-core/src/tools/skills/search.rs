use crate::tools::core::error::ToolError;
use crate::tools::skills::{SKILL_SEARCH_HELP, SkillRuntime, query};
use crate::tools::{SideEffect, ToolHandler, ToolHandlerOutput, ToolInvocationContext, ToolSchema};
use async_trait::async_trait;
use serde_json::{Value, json};

pub(super) fn skill_search_tool(runtime: SkillRuntime) -> Box<dyn ToolHandler> {
    Box::new(SkillSearch { runtime })
}

struct SkillSearch {
    runtime: SkillRuntime,
}

#[async_trait]
impl ToolHandler for SkillSearch {
    fn name(&self) -> &str {
        "skill_search"
    }
    fn toolset(&self) -> &'static str {
        "skills"
    }
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: self.name().to_string(),
            description: SKILL_SEARCH_HELP.to_string(),
            parameters: json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Natural language keywords describing the task or workflow. Use \"all\" or \"*\" to list available skills."
                },
                "limit": {
                    "type": "integer",
                    "description": "Maximum results to return. Defaults to 5 and is capped at 20."
                }
            },
            "required": ["query"]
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
            query::skill_search(self.runtime.clone(), args).await?,
        ))
    }
    fn parallel_safe(&self) -> bool {
        true
    }
    fn side_effect(&self) -> SideEffect {
        SideEffect::Read
    }
    fn idempotent(&self) -> bool {
        true
    }
}
