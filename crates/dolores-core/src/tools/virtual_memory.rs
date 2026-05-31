use crate::context::AgentContext;
use crate::tools::ToolSpec;
use anyhow::anyhow;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::Mutex;

pub(crate) fn create_virtual_memory_tools(context: Arc<Mutex<AgentContext>>) -> Vec<ToolSpec> {
    let mut tools = Vec::new();
    {
        let context = context.clone();
        let tool = ToolSpec::new(
            "update_agent_state",
            "Update the durable current goal and/or progress when they materially change. Use sparingly; do not update for minor observations or transient tool output.",
            json!({
                "goal": "string optional -- durable final objective for the current task",
                "progress": "string optional -- concise current progress / wake-up state"
            }),
            move |args: Value| {
                let context = context.clone();
                async move {
                    let goal = args.get("goal").and_then(Value::as_str).map(str::trim);
                    let progress = args.get("progress").and_then(Value::as_str).map(str::trim);
                    if goal.filter(|s| !s.is_empty()).is_none()
                        && progress.filter(|s| !s.is_empty()).is_none()
                    {
                        return Err(anyhow!("goal or progress is required"));
                    }
                    let mut context = context.lock().await;
                    if let Some(goal) = goal.filter(|s| !s.is_empty()) {
                        context.set_goal(goal);
                    }
                    if let Some(progress) = progress.filter(|s| !s.is_empty()) {
                        context.set_progress(progress);
                    }
                    Ok(json!({
                        "updated": true,
                        "goal": context.goal(),
                        "progress": context.progress()
                    }))
                }
            },
        );
        tools.push(tool);
    }
    tools
}
