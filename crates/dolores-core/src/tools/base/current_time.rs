use crate::tools::ToolSpec;
use chrono::{Local, Utc};
use serde_json::{Value, json};
use std::path::Path;
pub(crate) const NAME: &'static str = "current_time";
pub(crate) fn make(_root: impl AsRef<Path>) -> ToolSpec {
    let mut tool = ToolSpec::new(
        NAME,
        "Return the current system time and timezone information without using shell commands.",
        json!({}),
        move |_args: Value| current_time_impl(),
    );
    tool.is_readonly = true;
    tool
}

async fn current_time_impl() -> anyhow::Result<Value> {
    let local = Local::now();
    let utc = Utc::now();
    Ok(json!({
        "local": local.to_rfc3339(),
        "utc": utc.to_rfc3339(),
        "unix_timestamp_millis": local.timestamp_millis(),
        "timezone_name": std::env::var("TZ").ok().filter(|value| !value.trim().is_empty()),
    }))
}
