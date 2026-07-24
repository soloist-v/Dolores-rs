use crate::tools::core::error::ToolError;
use crate::tools::core::handler::{SideEffect, ToolHandler, ToolSchema};
use crate::tools::{ToolHandlerOutput, ToolInvocationContext};
use async_trait::async_trait;
use chrono::{Local, Utc};
use serde_json::{Value, json};
use std::time::Duration;

pub const NAME: &'static str = "current_time";
pub fn make() -> Box<dyn ToolHandler> {
    Box::new(CurrentTime)
}

pub struct CurrentTime;

#[async_trait]
impl ToolHandler for CurrentTime {
    fn name(&self) -> &str {
        NAME
    }

    fn aliases(&self) -> &'static [&'static str] {
        &["CurrentTime", "current-time", "current_time"]
    }

    fn toolset(&self) -> &'static str {
        "base"
    }

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: NAME.to_string(),
            description: "Return the current system time and timezone information without using shell commands.".to_string(),
            parameters: json!({}),
            strict: None,
        }
    }

    async fn execute(
        &self,
        _args: Value,
        _ctx: &ToolInvocationContext,
    ) -> Result<ToolHandlerOutput, ToolError> {
        let local = Local::now();
        let utc = Utc::now();
        let res = json!({
            "local": local.to_rfc3339(),
            "utc": utc.to_rfc3339(),
            "unix_timestamp_millis": local.timestamp_millis(),
            "timezone_name": std::env::var("TZ").ok().filter(|value| !value.trim().is_empty()),
        });
        Ok(ToolHandlerOutput::Json(res))
    }

    fn is_available(&self) -> bool {
        true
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

    fn timeout(&self) -> Option<Duration> {
        None
    }

    fn path_arguments(&self) -> &'static [&'static str] {
        &[]
    }

    fn emoji(&self) -> &'static str {
        "⏰"
    }
}
