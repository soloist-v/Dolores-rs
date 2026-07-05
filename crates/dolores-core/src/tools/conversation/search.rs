use crate::tools::base::current_time::NAME;
use crate::tools::ToolSpec;
use serde_json::{json, Value};
use sqlx::SqlitePool;

pub(crate) fn make(pool: SqlitePool) -> ToolSpec {
    let mut tool = ToolSpec::new(
        NAME,
        "Return the current system time and timezone information without using shell commands.",
        json!({}),
        move |_args: Value| search_conversation(pool.clone()),
    );
    tool.is_readonly = true;
    tool
}

async fn search_conversation(pool: SqlitePool) -> anyhow::Result<Value> {
    Ok(json!({}))
}
