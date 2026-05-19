use crate::agent::builder::{canonical_bootstrap_json, validate_bootstrap_json};
use crate::config::BootstrapSchemaConfig;
use crate::storage::{PrivateDir, SessionStore};
use crate::tools::{ToolRegistry, ToolSpec};
use crate::{Error, Result};
use anyhow::anyhow;
use ripgrep_api::SearchBuilder;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub(crate) struct AgentBuilderToolsConfig {
    pub private_dir: PrivateDir,
    pub bootstrap_path: String,
    pub target_chars: usize,
    pub hard_max_chars: usize,
    pub schema: BootstrapSchemaConfig,
    pub session_store: Option<SessionStore>,
}

pub(crate) fn create_agent_builder_tools(config: AgentBuilderToolsConfig) -> Result<ToolRegistry> {
    let mut registry = ToolRegistry::default();
    registry.register(read_bootstrap_tool(
        config.private_dir.clone(),
        config.bootstrap_path.clone(),
    )?)?;
    registry.register(write_bootstrap_tool(
        config.private_dir.clone(),
        config.bootstrap_path.clone(),
    )?)?;
    registry.register(edit_bootstrap_tool(
        config.private_dir.clone(),
        config.bootstrap_path.clone(),
    )?)?;
    registry.register(validate_bootstrap_tool(
        config.private_dir.clone(),
        config.bootstrap_path.clone(),
        config.target_chars,
        config.hard_max_chars,
        config.schema,
    )?)?;
    if let Some(session_store) = config.session_store {
        registry.register(search_session_archive_tool(session_store)?)?;
    }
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
        "Write or overwrite the fixed bootstrap JSON work file. The state should contain goal and progress. Pass either content as JSON string or state as object.",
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
        "Validate the fixed bootstrap JSON file. Required fields are goal and progress.",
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

fn search_session_archive_tool(session_store: SessionStore) -> Result<ToolSpec> {
    let mut tool = ToolSpec::new(
        "search_session_archive",
        "Search conversation.jsonl with a case-insensitive substring match. This is the complete append-only session conversation log.",
        json!({
            "pattern": "string -- text to search for",
            "limit": "integer optional -- max matches, default 20"
        }),
        move |args: Value| {
            let session_store = session_store.clone();
            async move {
                let pattern = args
                    .get("pattern")
                    .and_then(Value::as_str)
                    .ok_or_else(|| anyhow!("pattern is required"))?;
                let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
                if limit == 0 || pattern.trim().is_empty() {
                    return Ok(json!({"matches": [], "total": 0, "truncated_matches": false}));
                }
                let root = session_store.root().await;
                let targets = session_archive_targets(&root);
                let mut matches = Vec::new();
                for (label, actual_path) in targets {
                    if matches.len() >= limit {
                        break;
                    }
                    if !tokio::fs::try_exists(&actual_path).await? {
                        continue;
                    }
                    let remaining = limit.saturating_sub(matches.len());
                    let found = search_text_file_with_ripgrep(
                        label,
                        actual_path,
                        pattern.to_string(),
                        remaining,
                    )
                    .await?;
                    matches.extend(found);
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

async fn search_text_file_with_ripgrep(
    label: String,
    actual_path: PathBuf,
    pattern: String,
    limit: usize,
) -> anyhow::Result<Vec<Value>> {
    if pattern.trim().is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let matches = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<Value>> {
        let file = std::fs::File::open(&actual_path)?;
        let display_path = label.clone();
        let results = SearchBuilder::new(pattern)
            .fixed_strings()
            .ignore_case()
            .limit(limit)
            .search_reader_named(Path::new(&label), file)?;
        Ok(results
            .into_iter()
            .map(|mat| {
                let text = String::from_utf8_lossy(mat.text.as_ref()).into_owned();
                json!({
                    "path": display_path.clone(),
                    "line": mat.line,
                    "text": text.chars().take(500).collect::<String>(),
                })
            })
            .collect())
    })
    .await
    .map_err(|exc| anyhow!("ripgrep search task failed: {exc}"))??;
    Ok(matches)
}

fn session_archive_targets(root: &Path) -> Vec<(String, PathBuf)> {
    vec![("conversation.jsonl".into(), root.join("conversation.jsonl"))]
}

fn preview(value: &str) -> String {
    value.chars().take(120).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_bootstrap() -> String {
        serde_json::to_string(&json!({
            "goal": "goal",
            "progress": "continue"
        }))
        .unwrap()
    }

    fn slice_window_for_test(text: &str, offset: usize, max_chars: usize) -> Value {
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

    fn search_lines_for_test(path: &str, text: &str, pattern: &str, limit: usize) -> Value {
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

    #[tokio::test]
    async fn builder_tools_write_read_edit_and_validate() {
        let tmp = tempfile::tempdir().unwrap();
        let private_dir = PrivateDir::create(tmp.path().join(".dolores"))
            .await
            .unwrap();
        let registry = create_agent_builder_tools(AgentBuilderToolsConfig {
            private_dir: private_dir.clone(),
            bootstrap_path: "artifacts/test-bootstrap.json".into(),
            target_chars: 8000,
            hard_max_chars: 12000,
            schema: BootstrapSchemaConfig::default(),
            session_store: None,
        })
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

    #[tokio::test]
    async fn builder_tools_can_read_and_search_session_archives() {
        let tmp = tempfile::tempdir().unwrap();
        let private_dir = PrivateDir::create(tmp.path().join("private"))
            .await
            .unwrap();
        let session_store = SessionStore::create(tmp.path().join("session"))
            .await
            .unwrap();
        let user = rig_core::message::Message::user("finish the parser");
        session_store.append_message(&user).await.unwrap();
        let mut ctx = crate::context::AgentContext::new("sys", "id", vec![], Some(40));
        ctx.set_goal("build lua interpreter");
        ctx.set_progress("parser works; vm remains");
        ctx.add_user_message(rig_core::OneOrMany::one(
            rig_core::message::UserContent::text("finish the parser"),
        ));
        session_store.save_context(&ctx).await.unwrap();

        let registry = create_agent_builder_tools(AgentBuilderToolsConfig {
            private_dir,
            bootstrap_path: "artifacts/test-bootstrap.json".into(),
            target_chars: 8000,
            hard_max_chars: 12000,
            schema: BootstrapSchemaConfig::default(),
            session_store: Some(session_store),
        })
        .unwrap();
        assert_eq!(registry.all().len(), 5);
        let found = registry
            .get("search_session_archive")
            .unwrap()
            .run(json!({"pattern": "parser"}))
            .await
            .unwrap();
        assert_eq!(found["matches"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn text_slice_and_search_are_bounded() {
        let text = "alpha\nbeta\nalpha again";
        let sliced = slice_window_for_test(text, 0, 5);
        assert_eq!(sliced["content"], "alpha");
        let found = search_lines_for_test("snapshot", text, "alpha", 10);
        assert_eq!(found["matches"].as_array().unwrap().len(), 2);
    }
}
