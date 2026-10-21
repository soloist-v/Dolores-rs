use crate::tools::core::error::ToolError;
use crate::tools::skills::{SKILL_SEARCH_HELP, SkillRuntime, query};
use crate::tools::{Invocation, SideEffect, ToolOutput, ToolSchema};
use async_trait::async_trait;
use serde_json::{Value, json};

pub(super) fn skill_search_tool(runtime: SkillRuntime) -> crate::tools::Tool {
    (SkillSearch { runtime }).into_tool()
}

struct SkillSearch {
    runtime: SkillRuntime,
}

impl SkillSearch {
    pub(crate) fn into_tool(self) -> crate::tools::Tool {
        let name = ({ "skill_search" }).to_string();
        let schema = {
            ToolSchema {
                name: name.as_str().to_string(),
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
        };
        let mut metadata = crate::tools::ToolMetadata::new(schema, "skills");
        metadata.policy.parallel_safe = true;
        metadata.policy.side_effect = SideEffect::Read;
        metadata.policy.idempotent = true;
        crate::tools::Tool::client(metadata, self)
    }
}

#[async_trait]
impl crate::tools::ToolExecutor for SkillSearch {
    async fn execute(&self, args: Value, _ctx: &Invocation) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput::Json(
            query::skill_search(self.runtime.clone(), args).await?,
        ))
    }
}
