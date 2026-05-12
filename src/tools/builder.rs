use crate::agent::builder::{canonical_bootstrap_json, validate_bootstrap_json};
use crate::config::BootstrapSchemaConfig;
use crate::storage::PrivateDir;
use crate::tools::{ToolRegistry, ToolSpec};
use crate::{Error, Result};
use anyhow::anyhow;
use serde_json::{Value, json};

pub(crate) fn create_agent_builder_tools(
    private_dir: PrivateDir,
    source_archive_path: String,
    source_archive_rel_path: String,
    bootstrap_path: String,
    target_chars: usize,
    hard_max_chars: usize,
    schema: BootstrapSchemaConfig,
) -> Result<ToolRegistry> {
    let mut registry = ToolRegistry::default();
    registry.register(read_bootstrap_tool(
        private_dir.clone(),
        bootstrap_path.clone(),
    )?)?;
    registry.register(write_bootstrap_tool(
        private_dir.clone(),
        bootstrap_path.clone(),
    )?)?;
    registry.register(edit_bootstrap_tool(
        private_dir.clone(),
        bootstrap_path.clone(),
    )?)?;
    registry.register(validate_bootstrap_tool(
        private_dir.clone(),
        bootstrap_path.clone(),
        target_chars,
        hard_max_chars,
        schema,
    )?)?;
    registry.register(read_context_snapshot_tool(
        private_dir.clone(),
        source_archive_path.clone(),
        source_archive_rel_path.clone(),
    )?)?;
    registry.register(search_context_snapshot_tool(
        private_dir.clone(),
        source_archive_path,
        source_archive_rel_path,
    )?)?;
    registry.register(search_private_dir_tool(private_dir)?)?;
    Ok(registry)
}

fn read_bootstrap_tool(private_dir: PrivateDir, bootstrap_path: String) -> Result<ToolSpec> {
    let tool_path = bootstrap_path.clone();
    let mut tool = ToolSpec::new(
        "read_bootstrap_state",
        "Read the fixed bootstrap JSON work file if it already exists.",
        json!({}),
        move |_args: Value| {
            let private_dir = private_dir.clone();
            let bootstrap_path = tool_path.clone();
            async move {
                let content = private_dir.read_file_if_exists(&bootstrap_path).await;
                Ok(json!({
                    "exists": content.is_some(),
                    "path": bootstrap_path,
                    "content": content.unwrap_or_default(),
                }))
            }
        },
    );
    tool.is_readonly = true;
    Ok(tool)
}

fn write_bootstrap_tool(private_dir: PrivateDir, bootstrap_path: String) -> Result<ToolSpec> {
    Ok(ToolSpec::new(
        "write_bootstrap_state",
        "Write or overwrite the fixed bootstrap JSON work file. Pass either content as JSON string or state as object.",
        json!({
            "content": "string optional -- full bootstrap JSON",
            "state": "object optional -- full bootstrap state"
        }),
        move |args: Value| {
            let private_dir = private_dir.clone();
            let bootstrap_path = bootstrap_path.clone();
            async move {
                let text = if let Some(content) = args.get("content").and_then(Value::as_str) {
                    content.to_string()
                } else {
                    let state = args
                        .get("state")
                        .ok_or_else(|| anyhow!("content or state is required"))?;
                    serde_json::to_string_pretty(state)?
                };
                serde_json::from_str::<Value>(&text)
                    .map_err(|exc| anyhow!("content must be valid JSON before writing: {exc}"))?;
                let path = private_dir.write_file(&bootstrap_path, &text).await?;
                Ok(json!({"path": path, "chars": text.chars().count()}))
            }
        },
    ))
}

fn edit_bootstrap_tool(private_dir: PrivateDir, bootstrap_path: String) -> Result<ToolSpec> {
    Ok(ToolSpec::new(
        "edit_bootstrap_state",
        "Patch the bootstrap JSON text with a single exact replacement. The result must remain a JSON object.",
        json!({
            "old_string": "string -- exact substring to replace",
            "new_string": "string -- replacement text",
            "replace_all": "boolean optional -- replace every occurrence"
        }),
        move |args: Value| {
            let private_dir = private_dir.clone();
            let bootstrap_path = bootstrap_path.clone();
            async move {
                let Some(content) = private_dir.read_file_if_exists(&bootstrap_path).await else {
                    return Ok(
                        json!({"error": format!("Bootstrap JSON not found at {bootstrap_path}. Use write_bootstrap_state first."), "exists": false}),
                    );
                };
                let old = args.get("old_string").and_then(Value::as_str).unwrap_or("");
                let new = args.get("new_string").and_then(Value::as_str).unwrap_or("");
                let replace_all = args
                    .get("replace_all")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if old.is_empty() {
                    return Ok(json!({"error": "old_string must not be empty."}));
                }
                if old == new {
                    return Ok(json!({"error": "old_string and new_string are identical."}));
                }
                let count = content.matches(old).count();
                if count == 0 {
                    return Ok(
                        json!({"error": "old_string not found in bootstrap file.", "old_string_preview": preview(old)}),
                    );
                }
                if count > 1 && !replace_all {
                    return Ok(
                        json!({"error": format!("Found {count} matches of old_string; set replace_all=true or use a longer unique old_string."), "matches": count}),
                    );
                }
                let updated = if replace_all {
                    content.replace(old, new)
                } else {
                    content.replacen(old, new, 1)
                };
                let parsed: Value = match serde_json::from_str(&updated) {
                    Ok(value) => value,
                    Err(exc) => {
                        return Ok(
                            json!({"error": format!("Replace would produce invalid JSON: {exc}")}),
                        );
                    }
                };
                if !parsed.is_object() {
                    return Ok(json!({"error": "Replace would produce a non-object JSON root."}));
                }
                let path = private_dir.write_file(&bootstrap_path, &updated).await?;
                Ok(
                    json!({"path": path, "status": "edited", "replacements": if replace_all { count } else { 1 }, "chars": updated.chars().count()}),
                )
            }
        },
    ))
}

fn validate_bootstrap_tool(
    private_dir: PrivateDir,
    bootstrap_path: String,
    target_chars: usize,
    hard_max_chars: usize,
    schema: BootstrapSchemaConfig,
) -> Result<ToolSpec> {
    let mut tool = ToolSpec::new(
        "validate_bootstrap_state",
        "Validate the fixed bootstrap JSON file using schema and size budgets.",
        json!({}),
        move |_args: Value| {
            let private_dir = private_dir.clone();
            let bootstrap_path = bootstrap_path.clone();
            let schema = schema.clone();
            async move {
                let Some(content) = private_dir.read_file_if_exists(&bootstrap_path).await else {
                    return Ok(json!({
                        "ok": false,
                        "errors": [{"path": bootstrap_path, "message": "Bootstrap JSON file does not exist", "expected": "write_bootstrap_state must create it first"}],
                        "warnings": [],
                        "size": {"chars": 0, "target_chars": target_chars, "hard_max_chars": hard_max_chars, "within_target": true, "within_hard_limit": true}
                    }));
                };
                match validate_bootstrap_json(&content, target_chars, hard_max_chars, &schema) {
                    Ok((state, report)) => {
                        let mut value = serde_json::to_value(report)?;
                        value["canonical_chars"] =
                            json!(canonical_bootstrap_json(&state).chars().count());
                        Ok(value)
                    }
                    Err(Error::BootstrapInvalid(message)) => Ok(json!({
                        "ok": false,
                        "errors": [{"path": "$", "message": message}],
                        "warnings": [],
                        "size": {"chars": content.chars().count(), "target_chars": target_chars, "hard_max_chars": hard_max_chars, "within_target": content.chars().count() <= target_chars, "within_hard_limit": content.chars().count() <= hard_max_chars}
                    })),
                    Err(exc) => Err(anyhow!(exc)),
                }
            }
        },
    );
    tool.is_readonly = true;
    Ok(tool)
}

fn read_context_snapshot_tool(
    private_dir: PrivateDir,
    source_archive_path: String,
    source_archive_rel_path: String,
) -> Result<ToolSpec> {
    let mut tool = ToolSpec::new(
        "read_context_snapshot",
        "Read a slice of the archived Markdown context for the agent being rebuilt.",
        json!({
            "offset": "integer optional -- starting character offset, default 0",
            "max_chars": "integer optional -- maximum chars, default 8000"
        }),
        move |args: Value| {
            let private_dir = private_dir.clone();
            let source_archive_path = source_archive_path.clone();
            let source_archive_rel_path = source_archive_rel_path.clone();
            async move {
                let snapshot_text = private_dir.read_file(&source_archive_rel_path).await?;
                let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
                let max_chars = args
                    .get("max_chars")
                    .and_then(Value::as_u64)
                    .unwrap_or(8000)
                    .min(20_000) as usize;
                let mut value = slice_text(&snapshot_text, offset, max_chars);
                value["path"] = json!(source_archive_path);
                Ok(value)
            }
        },
    );
    tool.is_readonly = true;
    Ok(tool)
}

fn search_context_snapshot_tool(
    private_dir: PrivateDir,
    source_archive_path: String,
    source_archive_rel_path: String,
) -> Result<ToolSpec> {
    let mut tool = ToolSpec::new(
        "search_context_snapshot",
        "Search the archived Markdown context with a case-insensitive substring match.",
        json!({
            "pattern": "string -- text to search for",
            "limit": "integer optional -- max matches, default 20"
        }),
        move |args: Value| {
            let private_dir = private_dir.clone();
            let source_archive_path = source_archive_path.clone();
            let source_archive_rel_path = source_archive_rel_path.clone();
            async move {
                let snapshot_text = private_dir.read_file(&source_archive_rel_path).await?;
                let pattern = args
                    .get("pattern")
                    .and_then(Value::as_str)
                    .ok_or_else(|| anyhow!("pattern is required"))?;
                let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
                Ok(search_text(
                    &source_archive_path,
                    &snapshot_text,
                    pattern,
                    limit,
                ))
            }
        },
    );
    tool.is_readonly = true;
    Ok(tool)
}

fn search_private_dir_tool(private_dir: PrivateDir) -> Result<ToolSpec> {
    let mut tool = ToolSpec::new(
        "search_private_dir",
        "Search private_dir files with a case-insensitive substring match.",
        json!({
            "pattern": "string -- text to search for",
            "include": "string optional -- substring path filter",
            "limit": "integer optional -- max matches, default 20"
        }),
        move |args: Value| {
            let private_dir = private_dir.clone();
            async move {
                let pattern = args
                    .get("pattern")
                    .and_then(Value::as_str)
                    .ok_or_else(|| anyhow!("pattern is required"))?
                    .to_string();
                let include = args
                    .get("include")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
                let mut matches = Vec::new();
                for path in private_dir.list_files().await {
                    if !include.is_empty() && !path.contains(&include) {
                        continue;
                    }
                    if let Ok(content) = private_dir.read_file(&path).await {
                        let found = search_text(
                            &path,
                            &content,
                            &pattern,
                            limit.saturating_sub(matches.len()),
                        );
                        if let Some(items) = found.get("matches").and_then(Value::as_array) {
                            matches.extend(items.iter().cloned());
                        }
                    }
                    if matches.len() >= limit {
                        break;
                    }
                }
                Ok(
                    json!({"matches": matches, "total": matches.len(), "truncated_matches": matches.len() >= limit}),
                )
            }
        },
    );
    tool.is_readonly = true;
    Ok(tool)
}

fn slice_text(text: &str, offset: usize, max_chars: usize) -> Value {
    let total = text.chars().count();
    let content = text
        .chars()
        .skip(offset)
        .take(max_chars)
        .collect::<String>();
    json!({
        "offset": offset,
        "chars": content.chars().count(),
        "total_chars": total,
        "truncated": offset + content.chars().count() < total,
        "content": content,
    })
}

fn search_text(path: &str, text: &str, pattern: &str, limit: usize) -> Value {
    let needle = pattern.to_lowercase();
    let mut matches = Vec::new();
    if needle.is_empty() || limit == 0 {
        return json!({"matches": matches, "total": 0, "truncated_matches": false});
    }
    for (idx, line) in text.lines().enumerate() {
        if line.to_lowercase().contains(&needle) {
            matches.push(json!({
                "path": path,
                "line": idx + 1,
                "text": line.chars().take(500).collect::<String>(),
            }));
            if matches.len() >= limit {
                break;
            }
        }
    }
    json!({"matches": matches, "total": matches.len(), "truncated_matches": matches.len() >= limit})
}

fn preview(value: &str) -> String {
    value.chars().take(120).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_bootstrap() -> String {
        serde_json::to_string(&json!({
            "system_prompt": "sys",
            "identity": "id",
            "rules": ["rule"],
            "goal": "goal",
            "output_contract": "out",
            "facts": {"current_user_intent": "continue"},
            "working_memory": ["note"],
            "history": [{"role": "user", "content": "hello"}],
            "next_actions": ["continue"]
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn builder_tools_write_read_edit_and_validate() {
        let tmp = tempfile::tempdir().unwrap();
        let private_dir = PrivateDir::create(tmp.path().join(".dolores"))
            .await
            .unwrap();
        let registry = create_agent_builder_tools(
            private_dir.clone(),
            "archive.md".into(),
            "artifacts/archive.md".into(),
            "artifacts/test-bootstrap.json".into(),
            8000,
            12000,
            BootstrapSchemaConfig::default(),
        )
        .unwrap();
        private_dir
            .write_file("artifacts/archive.md", "hello archived context")
            .await
            .unwrap();
        registry
            .get("write_bootstrap_state")
            .unwrap()
            .run(json!({"content": valid_bootstrap()}))
            .await
            .unwrap();
        let read = registry
            .get("read_bootstrap_state")
            .unwrap()
            .run(json!({}))
            .await
            .unwrap();
        assert_eq!(read["exists"], true);
        registry
            .get("edit_bootstrap_state")
            .unwrap()
            .run(json!({"old_string": "continue", "new_string": "continue task"}))
            .await
            .unwrap();
        let report = registry
            .get("validate_bootstrap_state")
            .unwrap()
            .run(json!({}))
            .await
            .unwrap();
        assert_eq!(report["ok"], true);
    }

    #[test]
    fn search_and_read_snapshot_are_bounded() {
        let text = "alpha\nbeta\nalpha again";
        let sliced = slice_text(text, 0, 5);
        assert_eq!(sliced["content"], "alpha");
        let found = search_text("snapshot", text, "alpha", 10);
        assert_eq!(found["matches"].as_array().unwrap().len(), 2);
    }
}
