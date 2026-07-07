use crate::tools::ToolSpec;
use crate::tools::skills::{SKILL_SEARCH_HELP, SkillRuntime, query};
use serde_json::{Value, json};

pub(super) fn skill_search_tool(runtime: SkillRuntime) -> ToolSpec {
    let mut tool = ToolSpec::new(
        "skill_search",
        SKILL_SEARCH_HELP,
        json!({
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
        move |arguments: Value| {
            let runtime = runtime.clone();
            async move { query::skill_search(runtime, arguments).await }
        },
    );
    tool.is_readonly = true;
    tool
}
