use crate::tools::core::error::ToolError;
use crate::tools::core::handler::{SideEffect, ToolSchema};
use crate::tools::{Invocation, ToolOutput};
use async_trait::async_trait;
use chrono::{Local, Utc};
use serde_json::{Value, json};

pub const NAME: &'static str = "current_time";
pub fn make() -> crate::tools::Tool {
    (CurrentTime).into_tool()
}

pub struct CurrentTime;

impl CurrentTime {
    pub(crate) fn into_tool(self) -> crate::tools::Tool {
        let schema = {
            ToolSchema {
            name: NAME.to_string(),
            description: "Return the current system time and timezone information without using shell commands.".to_string(),
            parameters: json!({}),
            strict: None,
        }
        };
        let mut metadata = crate::tools::ToolMetadata::new(schema, "base");
        metadata.aliases = &["CurrentTime", "current-time", "current_time"];
        metadata.available = true;
        metadata.policy.parallel_safe = true;
        metadata.policy.side_effect = SideEffect::Read;
        metadata.policy.idempotent = true;
        metadata.policy.timeout = None;
        metadata.emoji = "⏰";
        crate::tools::Tool::client(metadata, self)
    }
}

#[async_trait]
impl crate::tools::ToolExecutor for CurrentTime {
    async fn execute(&self, _args: Value, _ctx: &Invocation) -> Result<ToolOutput, ToolError> {
        let local = Local::now();
        let utc = Utc::now();
        let res = json!({
            "local": local.to_rfc3339(),
            "utc": utc.to_rfc3339(),
            "unix_timestamp_millis": local.timestamp_millis(),
            "timezone_name": std::env::var("TZ").ok().filter(|value| !value.trim().is_empty()),
        });
        Ok(ToolOutput::Json(res))
    }
}
