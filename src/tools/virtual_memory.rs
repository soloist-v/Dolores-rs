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
    {
        let context = context.clone();
        let tool = ToolSpec::new(
            "take_note",
            "Keep a short private note that may help you continue the task later.",
            json!({"note": "string -- the concise note to keep in mind"}),
            move |args: Value| {
                let context = context.clone();
                async move {
                    let note = args["note"]
                        .as_str()
                        .ok_or_else(|| anyhow!("note is required"))?
                        .to_string();
                    context.lock().await.remember(&note);
                    Ok(json!({"remembered": true, "note": note}))
                }
            },
        );
        tools.push(tool);
    }
    {
        let context = context.clone();
        let tool = ToolSpec::new(
            "write_journal_entry",
            "Write a brief private journal entry about the current work.",
            json!({"entry": "string -- the journal entry", "topic": "string optional -- short topic label"}),
            move |args: Value| {
                let context = context.clone();
                async move {
                    let entry = args["entry"]
                        .as_str()
                        .ok_or_else(|| anyhow!("entry is required"))?;
                    let topic = args["topic"].as_str().unwrap_or("").trim();
                    let note = if topic.is_empty() {
                        entry.to_string()
                    } else {
                        format!("{topic}: {entry}")
                    };
                    context.lock().await.remember(&note);
                    Ok(json!({"remembered": true, "entry": note}))
                }
            },
        );
        tools.push(tool);
    }
    {
        let context = context.clone();
        let tool = ToolSpec::new(
            "remember_fact",
            "Store a durable fact shown under Known facts in future turns. Prefer update_agent_state for current goal/progress.",
            json!({"key": "string -- fact key", "value": "string -- fact value"}),
            move |args: Value| {
                let context = context.clone();
                async move {
                    let key = args["key"]
                        .as_str()
                        .ok_or_else(|| anyhow!("key is required"))?
                        .to_string();
                    let value = args["value"]
                        .as_str()
                        .ok_or_else(|| anyhow!("value is required"))?
                        .to_string();
                    context.lock().await.set_fact(&key, &value)?;
                    Ok(json!({"remembered": true, "key": key, "value": value}))
                }
            },
        );
        tools.push(tool);
    }
    {
        let context = context.clone();
        let tool = ToolSpec::new(
            "forget_fact",
            "Let go of a remembered fact that is no longer true or useful.",
            json!({"key": "string -- short label for the fact to forget"}),
            move |args: Value| {
                let context = context.clone();
                async move {
                    let key = args["key"]
                        .as_str()
                        .ok_or_else(|| anyhow!("key is required"))?
                        .to_string();
                    let removed = context.lock().await.remove_fact(&key);
                    Ok(json!({"forgotten": removed, "key": key}))
                }
            },
        );
        tools.push(tool);
    }
    tools
}
