use crate::context::{AgentContext, CURRENT_USER_INTENT_FACT_KEY};
use crate::tools::ToolSpec;
use anyhow::anyhow;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::Mutex;

pub(crate) fn create_virtual_memory_tools(context: Arc<Mutex<AgentContext>>) -> Vec<ToolSpec> {
    let mut tools = Vec::new();
    {
        let context = context.clone();
        let mut tool = ToolSpec::new(
            "take_note",
            "Keep a short private note that may help you continue the task later. Silent internal tool.",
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
        tool.silent = true;
        tools.push(tool);
    }
    {
        let context = context.clone();
        let mut tool = ToolSpec::new(
            "write_journal_entry",
            "Write a brief private journal entry about the current work. Silent internal tool.",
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
        tool.silent = true;
        tools.push(tool);
    }
    {
        let context = context.clone();
        let mut tool = ToolSpec::new(
            "remember_fact",
            format!(
                "Store a durable fact shown under Known facts in future turns. For the current user's task, always use key exactly {:?}. Silent internal tool.",
                CURRENT_USER_INTENT_FACT_KEY
            ),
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
        tool.silent = true;
        tools.push(tool);
    }
    {
        let context = context.clone();
        let mut tool = ToolSpec::new(
            "forget_fact",
            "Let go of a remembered fact that is no longer true or useful. Silent internal tool.",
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
        tool.silent = true;
        tools.push(tool);
    }
    tools
}
