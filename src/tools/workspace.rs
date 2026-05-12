use crate::tools::ToolSpec;
use anyhow::{Result, anyhow, bail};
use glob::glob;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::time::{Duration, timeout};

pub fn resolve_under_workspace(root: &Path, relative_path: &str) -> Result<PathBuf> {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let p = root.join(relative_path);
    let parent = if p.exists() {
        p.canonicalize()?
    } else {
        let parent = p.parent().unwrap_or(&root);
        std::fs::create_dir_all(parent)?;
        parent
            .canonicalize()?
            .join(p.file_name().unwrap_or_default())
    };
    if !parent.starts_with(&root) {
        bail!("Path escapes workspace root: {relative_path}");
    }
    Ok(p)
}

pub fn create_builtin_workspace_tools(root: PathBuf, names: &[String]) -> Result<Vec<ToolSpec>> {
    std::fs::create_dir_all(&root)?;
    let mut tools = Vec::new();
    let enabled = |name: &str| names.iter().any(|item| item == name);

    if enabled("list_files") {
        {
            let root = root.clone();
            let mut tool = ToolSpec::new(
                "list_files",
                "List files and directories in a workspace path.",
                json!({"path": "string -- relative directory path (default: '.')"}),
                move |args: Value| {
                    let root = root.clone();
                    async move {
                        let rel = args.get("path").and_then(Value::as_str).unwrap_or(".");
                        let dir = resolve_under_workspace(&root, rel)?;
                        if !dir.is_dir() {
                            return Ok(json!({"error": format!("Not a directory: {rel}")}));
                        }
                        let mut entries = Vec::new();
                        for entry in std::fs::read_dir(dir)? {
                            let path = entry?.path();
                            entries.push(
                                path.strip_prefix(&root)
                                    .unwrap_or(&path)
                                    .to_string_lossy()
                                    .replace('\\', "/"),
                            );
                        }
                        entries.sort();
                        Ok(json!({"path": rel, "entries": entries}))
                    }
                },
            );
            tool.is_readonly = true;
            tools.push(tool);
        }
    }

    if enabled("glob") {
        {
            let root = root.clone();
            let mut tool = ToolSpec::new(
                "glob",
                "Find files by glob pattern. Returns matching file paths sorted alphabetically.",
                json!({"pattern": "string -- glob pattern", "path": "string (optional)", "limit": "integer (optional, default 50)"}),
                move |args: Value| {
                    let root = root.clone();
                    async move {
                        let pattern = args
                            .get("pattern")
                            .and_then(Value::as_str)
                            .ok_or_else(|| anyhow!("pattern is required"))?;
                        let search_path = args.get("path").and_then(Value::as_str).unwrap_or(".");
                        let limit =
                            args.get("limit").and_then(Value::as_u64).unwrap_or(50) as usize;
                        let dir = resolve_under_workspace(&root, search_path)?;
                        if !dir.is_dir() {
                            return Ok(json!({"error": format!("Not a directory: {search_path}")}));
                        }
                        let full_pattern = dir.join(pattern).to_string_lossy().to_string();
                        let skip = [
                            ".venv",
                            ".git",
                            "__pycache__",
                            "node_modules",
                            ".idea",
                            ".pytest_cache",
                        ];
                        let mut files = Vec::new();
                        for item in glob(&full_pattern)?.flatten() {
                            let rel = item
                                .strip_prefix(&root)
                                .unwrap_or(&item)
                                .to_string_lossy()
                                .replace('\\', "/");
                            if skip.iter().any(|s| rel.split('/').any(|p| p == *s)) {
                                continue;
                            }
                            files.push(json!({"path": rel, "is_dir": item.is_dir()}));
                        }
                        files.sort_by_key(|v| v["path"].as_str().unwrap_or("").to_string());
                        files.truncate(limit);
                        Ok(json!({"files": files, "total": files.len()}))
                    }
                },
            );
            tool.is_readonly = true;
            tools.push(tool);
        }
    }

    if enabled("read_file") {
        {
            let root = root.clone();
            let mut tool = ToolSpec::new(
                "read_file",
                "Read a UTF-8 text file from the workspace.",
                json!({"path": "string -- relative file path"}),
                move |args: Value| {
                    let root = root.clone();
                    async move {
                        let rel = args
                            .get("path")
                            .and_then(Value::as_str)
                            .ok_or_else(|| anyhow!("path is required"))?;
                        let path = resolve_under_workspace(&root, rel)?;
                        if !path.exists() {
                            return Ok(json!({"error": format!("File not found: {rel}")}));
                        }
                        Ok(json!({"path": rel, "content": std::fs::read_to_string(path)?}))
                    }
                },
            );
            tool.is_readonly = true;
            tools.push(tool);
        }
    }

    if enabled("write_file") {
        {
            let root = root.clone();
            tools.push(ToolSpec::new(
            "write_file",
            "Write a UTF-8 text file under the workspace.",
            json!({"path": "string -- relative file path", "content": "string -- file content"}),
            move |args: Value| {
                let root = root.clone();
                async move {
                    let rel = args
                        .get("path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| anyhow!("path is required"))?;
                    let content = args.get("content").and_then(Value::as_str).unwrap_or("");
                    let path = resolve_under_workspace(&root, rel)?;
                    if let Some(parent) = path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    std::fs::write(&path, content)?;
                    Ok(json!({"path": rel, "chars": content.len(), "status": "written"}))
                }
            },
        ));
        }
    }

    if enabled("edit_file") {
        {
            let root = root.clone();
            tools.push(ToolSpec::new(
            "edit_file",
            "Edit a UTF-8 text file by replacing old_string with new_string.",
            json!({
                "path": "string -- relative file path",
                "old_string": "string -- text to replace; empty creates missing file",
                "new_string": "string -- replacement text",
                "replace_all": "boolean optional -- replace all matches"
            }),
            move |args: Value| {
                let root = root.clone();
                async move {
                    let rel = args.get("path").and_then(Value::as_str).ok_or_else(|| anyhow!("path is required"))?;
                    let old = args.get("old_string").and_then(Value::as_str).unwrap_or("");
                    let new = args.get("new_string").and_then(Value::as_str).unwrap_or("");
                    let replace_all = args.get("replace_all").and_then(Value::as_bool).unwrap_or(false);
                    let path = resolve_under_workspace(&root, rel)?;
                    if !path.exists() {
                        if old.is_empty() {
                            if let Some(parent) = path.parent() { std::fs::create_dir_all(parent)?; }
                            std::fs::write(&path, new)?;
                            return Ok(json!({"path": rel, "status": "created", "chars": new.len()}));
                        }
                        return Ok(json!({"error": format!("File not found: {rel}")}));
                    }
                    if old.is_empty() {
                        return Ok(json!({"error": "old_string is empty but file already exists."}));
                    }
                    if old == new {
                        return Ok(json!({"error": "old_string and new_string are identical."}));
                    }
                    let content = std::fs::read_to_string(&path)?;
                    let count = content.matches(old).count();
                    if count == 0 {
                        return Ok(json!({"error": format!("old_string not found in {rel}."), "old_string_preview": old.chars().take(200).collect::<String>()}));
                    }
                    if count > 1 && !replace_all {
                        return Ok(json!({"error": format!("Found {count} matches of old_string in {rel}. Set replace_all=true to replace all, or provide more context to uniquely identify one."), "matches": count}));
                    }
                    let updated = if replace_all { content.replace(old, new) } else { content.replacen(old, new, 1) };
                    std::fs::write(&path, &updated)?;
                    Ok(json!({"path": rel, "status": "edited", "replacements": if replace_all { count } else { 1 }, "chars": updated.len()}))
                }
            },
        ));
        }
    }

    if enabled("run_command") {
        {
            let root = root.clone();
            tools.push(ToolSpec::new(
            "run_command",
            "Run a shell command in the workspace root. Use for builds, tests, and diagnostics.",
            json!({"command": "string -- shell command", "timeout": "integer optional -- milliseconds, max 120000"}),
            move |args: Value| {
                let root = root.clone();
                async move {
                    let command = args.get("command").and_then(Value::as_str).ok_or_else(|| anyhow!("command is required"))?;
                    let timeout_ms = args.get("timeout").and_then(Value::as_u64).unwrap_or(30_000).min(120_000);
                    let mut cmd = if cfg!(windows) {
                        let mut c = Command::new("cmd");
                        c.arg("/C").arg(command);
                        c
                    } else {
                        let mut c = Command::new("sh");
                        c.arg("-c").arg(command);
                        c
                    };
                    cmd.current_dir(&root).stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::piped());
                    let mut child = cmd.spawn()?;
                    if let Some(mut stdin) = child.stdin.take() {
                        let _ = stdin.shutdown().await;
                    }
                    match timeout(Duration::from_millis(timeout_ms), child.wait_with_output()).await {
                        Ok(Ok(output)) => {
                            let mut stdout = String::from_utf8_lossy(&output.stdout).to_string();
                            let mut stderr = String::from_utf8_lossy(&output.stderr).to_string();
                            if stdout.len() > 8000 { stdout.truncate(8000); stdout.push_str("\n... (truncated)"); }
                            if stderr.len() > 4000 { stderr.truncate(4000); stderr.push_str("\n... (truncated)"); }
                            Ok(json!({"command": command, "returncode": output.status.code().unwrap_or(-1), "stdout": stdout, "stderr": stderr}))
                        }
                        Ok(Err(exc)) => Ok(json!({"error": exc.to_string(), "command": command})),
                        Err(_) => Ok(json!({"error": format!("Command timed out after {}s", timeout_ms / 1000), "command": command})),
                    }
                }
            },
        ));
        }
    }

    Ok(tools)
}

pub fn create_builtin_workspace_tool(root: PathBuf, name: &str) -> Result<ToolSpec> {
    let tools = create_builtin_workspace_tools(root, &[name.to_string()])?;
    tools
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("unknown builtin tool: {name}"))
}

pub fn parse_rg_json(out: Value, limit: usize) -> Value {
    if out.get("error").is_some() {
        return out;
    }
    let stdout = out.get("stdout").and_then(Value::as_str).unwrap_or("");
    let mut matches = Vec::new();
    for line in stdout.lines() {
        if matches.len() >= limit {
            break;
        }
        let Ok(obj) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if obj.get("type").and_then(Value::as_str) != Some("match") {
            continue;
        }
        let data = &obj["data"];
        let path = data["path"]["text"]
            .as_str()
            .unwrap_or("")
            .replace('\\', "/");
        let line_no = data["line_number"].as_i64().unwrap_or(0);
        let text = data["lines"]["text"]
            .as_str()
            .unwrap_or("")
            .trim_end_matches('\n')
            .chars()
            .take(500)
            .collect::<String>();
        matches.push(json!({"path": path, "line": line_no, "text": text}));
    }
    json!({
        "matches": matches,
        "total": matches.len(),
        "truncated_matches": matches.len() >= limit,
        "stdout_truncated": out.get("stdout_truncated").and_then(Value::as_bool).unwrap_or(false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_path_escape() {
        let tmp = tempfile::tempdir().unwrap();
        let err = resolve_under_workspace(tmp.path(), "../x").unwrap_err();
        assert!(err.to_string().contains("escapes"));
    }

    #[test]
    fn builtin_allowlist_controls_registered_tools() {
        let tmp = tempfile::tempdir().unwrap();
        let tools = create_builtin_workspace_tools(tmp.path().to_path_buf(), &["read_file".into()])
            .unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "read_file");
    }
}
