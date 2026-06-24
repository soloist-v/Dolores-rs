use crate::tools::ToolSpec;
use crate::utils::AsPosixPath;
use crate::utils::text::stable_text_hash;
use anyhow::{Result, anyhow, bail};
use chrono::{Local, Utc};
use glob::glob;
use regex::Regex;
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::time::{Duration, timeout};

const DEFAULT_READ_MAX_CHARS: usize = 12_000;
const MAX_READ_CHARS: usize = 64_000;
const PREVIEW_CHARS: usize = 240;
const EXPECTED_HASH_MISSING: &str = ".missing";
const MAX_WORKSPACE_LIST_RETURNED: usize = 200;
const DEFAULT_DELETE_LIMIT: usize = 200;
const MAX_DELETE_LIMIT: usize = 1_000;
const PROTECTED_DELETE_DIRS: &[&str] = &[".git", ".dolores"];
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Resolve a write target under the workspace `root`.
///
/// Both relative and absolute paths are accepted; the only constraint is that the
/// final location must stay inside the workspace. Relative paths resolve from
/// `root`, absolute paths are used as-is. `..` traversal is allowed as long as it
/// does not escape the workspace. A lexical pre-check guards against creating
/// directories outside the workspace before the canonicalized check runs.
pub async fn resolve_under_workspace_async(root: &Path, relative_path: &str) -> Result<PathBuf> {
    let requested = Path::new(relative_path);
    let requested_abs = if requested.is_absolute() {
        requested.to_path_buf()
    } else {
        root.join(requested)
    };
    // Resolve `.`/`..` lexically so traversal cannot escape the later checks.
    let lexical = normalize_lexically(&requested_abs);

    let canonical_root = match tokio::fs::canonicalize(root).await {
        Ok(root) => root,
        Err(_) => root.to_path_buf(),
    };

    // Guard against filesystem side effects (create_dir_all) outside the
    // workspace: canonicalize the deepest existing ancestor and ensure it stays
    // within the workspace before creating anything. Canonicalizing avoids
    // Windows verbatim-prefix (`\\?\`) vs plain-path comparison mismatches.
    let mut ancestor = lexical.as_path();
    let canonical_ancestor = loop {
        match tokio::fs::canonicalize(ancestor).await {
            Ok(path) => break path,
            Err(_) => match ancestor.parent() {
                Some(parent) => ancestor = parent,
                None => break ancestor.to_path_buf(),
            },
        }
    };
    if !canonical_ancestor.starts_with(&canonical_root) {
        bail!("Path escapes workspace root: {relative_path}");
    }

    let resolved = if tokio::fs::try_exists(&lexical).await? {
        tokio::fs::canonicalize(&lexical).await?
    } else {
        let parent = lexical.parent().unwrap_or(&canonical_root);
        tokio::fs::create_dir_all(parent).await?;
        tokio::fs::canonicalize(parent)
            .await?
            .join(lexical.file_name().unwrap_or_default())
    };
    if !resolved.starts_with(&canonical_root) {
        bail!("Path escapes workspace root: {relative_path}");
    }
    Ok(resolved)
}

/// Normalize a path lexically (resolving `.` and `..`) without touching the
/// filesystem. Used as a fast, side-effect-free guard before any I/O.
fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(Component::ParentDir.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn resolve_read_path(root: &Path, requested_path: &str) -> PathBuf {
    let requested = Path::new(requested_path);
    if requested.is_absolute() {
        requested.to_path_buf()
    } else {
        root.join(requested)
    }
}

pub async fn create_builtin_workspace_tools(
    root: PathBuf,
    names: &[String],
) -> Result<Vec<ToolSpec>> {
    tokio::fs::create_dir_all(&root).await?;
    let mut tools = Vec::new();
    let enabled = |name: &str| names.iter().any(|item| item == name);

    if enabled("current_time") {
        let mut tool = ToolSpec::new(
            "current_time",
            "Return the current system time and timezone information without using shell commands.",
            json!({}),
            move |_args: Value| async move {
                let local = Local::now();
                let utc = Utc::now();
                Ok(json!({
                    "local": local.to_rfc3339(),
                    "utc": utc.to_rfc3339(),
                    "unix_timestamp_millis": local.timestamp_millis(),
                    "timezone_name": std::env::var("TZ").ok().filter(|value| !value.trim().is_empty()),
                }))
            },
        );
        tool.is_readonly = true;
        tools.push(tool);
    }

    if enabled("list_files") {
        {
            let root = root.clone();
            let mut tool = ToolSpec::new(
                "list_files",
                "List direct children of one directory. Relative paths resolve from the workspace; absolute paths and parent-directory traversal are allowed because this tool is read-only. Prefer this over glob when browsing a known directory or filtering its immediate children by name regex. Returns file size metadata.",
                json!({
                    "path": "string -- directory path; relative paths resolve from the workspace, absolute paths are allowed (default: '.')",
                    "include_regex": "string optional -- include direct child names matched by this regex; null or empty means all",
                    "exclude_regex": "string optional -- exclude direct child names matched by this regex; null or empty means none",
                    "include_hidden": "boolean optional -- include dotfiles",
                    "slice": "array optional -- [start, stop, step] over filtered sorted entries; null/[]/[start]/[start, stop] are normalized; stop may be null; max returned entries is clamped internally"
                }),
                move |args: Value| {
                    let root = root.clone();
                    async move {
                        let rel = args.get("path").and_then(Value::as_str).unwrap_or(".");
                        let include_regex =
                            parse_list_files_regex(args.get("include_regex"), "include_regex")?;
                        let exclude_regex =
                            parse_list_files_regex(args.get("exclude_regex"), "exclude_regex")?;
                        let include_hidden = args
                            .get("include_hidden")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let requested_slice =
                            parse_workspace_slice(args.get("slice"), "list_files")?;
                        let dir = resolve_read_path(&root, rel);
                        let meta = match tokio::fs::metadata(&dir).await {
                            Ok(meta) => meta,
                            Err(_) => {
                                return Ok(json!({"error": format!("Not a directory: {rel}")}));
                            }
                        };
                        if !meta.is_dir() {
                            return Ok(json!({"error": format!("Not a directory: {rel}")}));
                        }
                        let mut entries = Vec::new();
                        let mut read_dir = tokio::fs::read_dir(dir).await?;
                        while let Some(entry) = read_dir.next_entry().await? {
                            let path = entry.path();
                            let name = entry.file_name().to_string_lossy().to_string();
                            if !include_hidden && name.starts_with('.') {
                                continue;
                            }
                            if !matches_list_files_regexes(
                                include_regex.as_ref(),
                                exclude_regex.as_ref(),
                                &name,
                            ) {
                                continue;
                            }
                            let meta = entry.metadata().await?;
                            let is_dir = meta.is_dir();
                            entries.push(json!({
                                "path": workspace_relative(&root, &path),
                                "name": name,
                                "is_dir": is_dir,
                                "size_bytes": if is_dir { Value::Null } else { json!(meta.len()) },
                            }));
                        }
                        entries.sort_by_key(|v| v["path"].as_str().unwrap_or("").to_string());
                        let total = entries.len();
                        let selection = select_workspace_values(entries, requested_slice);
                        Ok(json!({
                            "path": rel,
                            "include_regex": include_regex.as_ref().map(Regex::as_str),
                            "exclude_regex": exclude_regex.as_ref().map(Regex::as_str),
                            "entries": selection.entries,
                            "total": total,
                            "slice": [selection.start, selection.stop, selection.step],
                            "returned_count": selection.returned_count,
                            "has_more": selection.has_more,
                            "next_slice": selection.next_slice.map(|slice| json!([slice.start, slice.stop, slice.step])),
                        }))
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
                "Recursively find file system paths by glob pattern. Relative patterns resolve from the workspace; absolute patterns and parent-directory traversal are allowed because this tool is read-only. For direct children of a known workspace directory, prefer list_files with name regex filters.",
                json!({
                    "pattern": "string -- glob pattern; relative patterns resolve from the workspace, absolute patterns are allowed",
                    "slice": "array optional -- [start, stop, step] over sorted matches; null/[]/[start]/[start, stop] are normalized; stop may be null; max returned entries is clamped internally"
                }),
                move |args: Value| {
                    let root = root.clone();
                    async move {
                        let pattern = args
                            .get("pattern")
                            .and_then(Value::as_str)
                            .ok_or_else(|| anyhow!("pattern is required"))?;
                        let requested_slice = parse_workspace_slice(args.get("slice"), "glob")?;
                        let root_for_glob = tokio::fs::canonicalize(&root)
                            .await
                            .unwrap_or_else(|_| root.clone());
                        let full_pattern =
                            root_for_glob.join(pattern).to_string_lossy().to_string();
                        let mut files =
                            tokio::task::spawn_blocking(move || -> Result<Vec<Value>> {
                                let mut files = Vec::new();
                                for item in glob(&full_pattern)?.flatten() {
                                    let rel = item
                                        .strip_prefix(&root_for_glob)
                                        .unwrap_or(&item)
                                        .as_posix_path();
                                    files.push(json!({"path": rel, "is_dir": item.is_dir()}));
                                }
                                Ok(files)
                            })
                            .await??;
                        files.sort_by_key(|v| v["path"].as_str().unwrap_or("").to_string());
                        let total = files.len();
                        let selection = select_workspace_values(files, requested_slice);
                        Ok(json!({
                            "pattern": pattern,
                            "files": selection.entries,
                            "total": total,
                            "slice": [selection.start, selection.stop, selection.step],
                            "returned_count": selection.returned_count,
                            "has_more": selection.has_more,
                            "next_slice": selection.next_slice.map(|slice| json!([slice.start, slice.stop, slice.step])),
                        }))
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
                "Read a UTF-8 text file. Relative paths resolve from the workspace; absolute paths and parent-directory traversal are allowed because this tool is read-only. Output is bounded by default; use offset/max_chars or start_line/end_line for large files, or tail_lines to read the end of a file.",
                json!({
                    "path": "string -- file path; relative paths resolve from the workspace, absolute paths are allowed",
                    "offset": "integer optional -- character offset to start reading",
                    "max_chars": "integer optional -- max characters to return, default 12000, max 64000",
                    "start_line": "integer optional -- 1-based start line",
                    "end_line": "integer optional -- inclusive 1-based end line",
                    "tail_lines": "integer optional -- return only the last N lines counted from EOF; takes precedence over offset/start_line/end_line"
                }),
                move |args: Value| {
                    let root = root.clone();
                    async move {
                        let rel = args
                            .get("path")
                            .and_then(Value::as_str)
                            .ok_or_else(|| anyhow!("path is required"))?;
                        let path = resolve_read_path(&root, rel);
                        if !tokio::fs::try_exists(&path).await? {
                            return Ok(json!({"error": format!("File not found: {rel}")}));
                        }
                        let content = tokio::fs::read_to_string(&path).await?;
                        let max_chars =
                            args.get("max_chars")
                                .and_then(Value::as_u64)
                                .unwrap_or(DEFAULT_READ_MAX_CHARS as u64)
                                .min(MAX_READ_CHARS as u64) as usize;
                        let selection = select_file_content(
                            &content,
                            args.get("offset")
                                .and_then(Value::as_u64)
                                .map(|v| v as usize),
                            args.get("start_line")
                                .and_then(Value::as_u64)
                                .map(|v| v as usize),
                            args.get("end_line")
                                .and_then(Value::as_u64)
                                .map(|v| v as usize),
                            args.get("tail_lines")
                                .and_then(Value::as_u64)
                                .map(|v| v as usize),
                            max_chars,
                        );
                        Ok(json!({
                            "path": rel,
                            "content": selection.content,
                            "chars": selection.content.chars().count(),
                            "total_chars": content.chars().count(),
                            "start_offset": selection.start_offset,
                            "end_offset": selection.end_offset,
                            "start_line": selection.start_line,
                            "end_line": selection.end_line,
                            "truncated": selection.truncated,
                            "content_hash": stable_text_hash(&content),
                        }))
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
            "Write a UTF-8 text file under the workspace. Prefer edit_file or patch_file for modifying existing large files.",
            json!({
                "path": "string -- file path; relative paths resolve from the workspace, absolute paths are allowed as long as they stay inside the workspace",
                "content": "string -- file content",
                "overwrite": "boolean optional -- allow replacing an existing file, default true",
                "expected_hash": "string optional -- require the current file hash before overwriting; use '.missing' to require that the file does not exist before creating"
            }),
            move |args: Value| {
                let root = root.clone();
                async move {
                    let rel = args
                        .get("path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| anyhow!("path is required"))?;
                    let content = args.get("content").and_then(Value::as_str).unwrap_or("");
                    let overwrite = args.get("overwrite").and_then(Value::as_bool).unwrap_or(true);
                    let path = resolve_under_workspace_async(&root, rel).await?;
                    if tokio::fs::try_exists(&path).await? {
                        if !overwrite {
                            return Ok(json!({"error": format!("File already exists: {rel}"), "path": rel}));
                        }
                        if expected_hash_is_missing(args.get("expected_hash")) {
                            return Ok(json!({
                                "error": "expected_hash was .missing but file already exists",
                                "path": rel,
                            }));
                        }
                        let existing = tokio::fs::read_to_string(&path).await?;
                        if let Some(err) = check_expected_hash(&existing, args.get("expected_hash")) {
                            return Ok(err);
                        }
                    } else if args.get("expected_hash").is_some()
                        && !expected_hash_is_missing(args.get("expected_hash")) {
                        return Ok(json!({"error": "expected_hash was provided but file does not exist", "path": rel}));
                    }
                    if let Some(parent) = path.parent() {
                        tokio::fs::create_dir_all(parent).await?;
                    }
                    tokio::fs::write(&path, content).await?;
                    Ok(json!({
                        "path": rel,
                        "chars": content.chars().count(),
                        "bytes": content.len(),
                        "content_hash": stable_text_hash(content),
                        "status": "written",
                    }))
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
                "path": "string -- file path; relative paths resolve from the workspace, absolute paths are allowed as long as they stay inside the workspace",
                "old_string": "string -- text to replace; empty creates missing file",
                "new_string": "string -- replacement text",
                "replace_all": "boolean optional -- replace all matches",
                "expected_hash": "string optional -- require the current file hash before editing"
            }),
            move |args: Value| {
                let root = root.clone();
                async move {
                    let rel = args.get("path").and_then(Value::as_str).ok_or_else(|| anyhow!("path is required"))?;
                    let old = args.get("old_string").and_then(Value::as_str).unwrap_or("");
                    let new = args.get("new_string").and_then(Value::as_str).unwrap_or("");
                    let replace_all = args.get("replace_all").and_then(Value::as_bool).unwrap_or(false);
                    let path = resolve_under_workspace_async(&root, rel).await?;
                    if !tokio::fs::try_exists(&path).await? {
                        if old.is_empty() {
                            if let Some(parent) = path.parent() { tokio::fs::create_dir_all(parent).await?; }
                            tokio::fs::write(&path, new).await?;
                            return Ok(json!({
                                "path": rel,
                                "status": "created",
                                "chars": new.chars().count(),
                                "bytes": new.len(),
                                "content_hash": stable_text_hash(new),
                            }));
                        }
                        return Ok(json!({"error": format!("File not found: {rel}")}));
                    }
                    if old.is_empty() {
                        return Ok(json!({"error": "old_string is empty but file already exists."}));
                    }
                    if old == new {
                        return Ok(json!({"error": "old_string and new_string are identical."}));
                    }
                    let content = tokio::fs::read_to_string(&path).await?;
                    if let Some(err) = check_expected_hash(&content, args.get("expected_hash")) {
                        return Ok(err);
                    }
                    let count = content.matches(old).count();
                    if count == 0 {
                        return Ok(json!({"error": format!("old_string not found in {rel}."), "old_string_preview": old.chars().take(200).collect::<String>()}));
                    }
                    if count > 1 && !replace_all {
                        return Ok(json!({"error": format!("Found {count} matches of old_string in {rel}. Set replace_all=true to replace all, or provide more context to uniquely identify one."), "matches": count}));
                    }
                    let updated = if replace_all { content.replace(old, new) } else { content.replacen(old, new, 1) };
                    tokio::fs::write(&path, &updated).await?;
                    Ok(json!({
                        "path": rel,
                        "status": "edited",
                        "replacements": if replace_all { count } else { 1 },
                        "chars": updated.chars().count(),
                        "bytes": updated.len(),
                        "old_hash": stable_text_hash(&content),
                        "content_hash": stable_text_hash(&updated),
                    }))
                }
            },
        ));
        }
    }

    if enabled("patch_file") {
        {
            let root = root.clone();
            tools.push(ToolSpec::new(
            "patch_file",
            "Apply multiple exact text replacements to a UTF-8 file. Prefer this for multi-location edits instead of rewriting the whole file.",
            json!({
                "path": "string -- file path; relative paths resolve from the workspace, absolute paths are allowed as long as they stay inside the workspace",
                "patches": "array -- each item has old_string, new_string, and optional replace_all",
                "expected_hash": "string optional -- require the current file hash before patching"
            }),
            move |args: Value| {
                let root = root.clone();
                async move {
                    let rel = args
                        .get("path")
                        .and_then(Value::as_str)
                        .ok_or_else(|| anyhow!("path is required"))?;
                    let path = resolve_under_workspace_async(&root, rel).await?;
                    if !tokio::fs::try_exists(&path).await? {
                        return Ok(json!({"error": format!("File not found: {rel}")}));
                    }
                    let content = tokio::fs::read_to_string(&path).await?;
                    if let Some(err) = check_expected_hash(&content, args.get("expected_hash")) {
                        return Ok(err);
                    }
                    let patches = parse_patch_ops(args.get("patches"))?;
                    if patches.is_empty() {
                        return Ok(json!({"error": "patches must contain at least one replacement"}));
                    }
                    let mut updated = content.clone();
                    let mut applied = Vec::new();
                    for (idx, patch) in patches.iter().enumerate() {
                        if patch.old_string.is_empty() {
                            return Ok(json!({"error": "old_string must not be empty", "patch_index": idx}));
                        }
                        if patch.old_string == patch.new_string {
                            return Ok(json!({"error": "old_string and new_string are identical", "patch_index": idx}));
                        }
                        let count = updated.matches(&patch.old_string).count();
                        if count == 0 {
                            return Ok(json!({
                                "error": format!("old_string not found in {rel}."),
                                "patch_index": idx,
                                "old_string_preview": patch.old_string.chars().take(PREVIEW_CHARS).collect::<String>(),
                            }));
                        }
                        if count > 1 && !patch.replace_all {
                            return Ok(json!({
                                "error": format!("Found {count} matches for patch {idx}. Set replace_all=true or provide more context."),
                                "patch_index": idx,
                                "matches": count,
                            }));
                        }
                        updated = if patch.replace_all {
                            updated.replace(&patch.old_string, &patch.new_string)
                        } else {
                            updated.replacen(&patch.old_string, &patch.new_string, 1)
                        };
                        applied.push(json!({
                            "patch_index": idx,
                            "replacements": if patch.replace_all { count } else { 1 },
                        }));
                    }
                    tokio::fs::write(&path, &updated).await?;
                    Ok(json!({
                        "path": rel,
                        "status": "patched",
                        "patches": applied,
                        "chars": updated.chars().count(),
                        "bytes": updated.len(),
                        "old_hash": stable_text_hash(&content),
                        "content_hash": stable_text_hash(&updated),
                    }))
                }
            },
        ));
        }
    }

    if enabled("delete_path") {
        {
            let root = root.clone();
            tools.push(ToolSpec::new(
                "delete_path",
                "Delete files or directories under the workspace. Prefer this over shell commands for deletion because it refuses paths outside the workspace and protects .git/.dolores. Use dry_run=true to preview pattern matches.",
                json!({
                    "path": "string optional -- file or directory path to delete; relative paths resolve from the workspace, absolute paths are allowed as long as they stay inside the workspace",
                    "pattern": "string optional -- glob pattern to delete multiple paths; relative patterns resolve from the workspace, absolute patterns are allowed but only matches inside the workspace are deleted",
                    "recursive": "boolean optional -- required to delete directories",
                    "dry_run": "boolean optional -- preview matched targets without deleting",
                    "limit": "integer optional -- maximum pattern matches, default 200, max 1000"
                }),
                move |args: Value| {
                    let root = root.clone();
                    async move { run_delete_path_tool(&root, args).await }
                },
            ));
        }
    }

    if enabled("shell_command") {
        {
            let root = root.clone();
            tools.push(ToolSpec::new(
            "shell_command",
            shell_command_description(),
            json!({"command": "string -- shell command", "timeout": "integer optional -- milliseconds, max 120000"}),
            move |args: Value| {
                let root = root.clone();
                async move {
                    let command = args.get("command").and_then(Value::as_str).ok_or_else(|| anyhow!("command is required"))?;
                    let timeout_ms = args.get("timeout").and_then(Value::as_u64).unwrap_or(30_000).min(120_000);
                    let mut cmd = if cfg!(windows) {
                        let mut c = Command::new("powershell.exe");
                        c.arg("-NoLogo")
                            .arg("-NoProfile")
                            .arg("-NonInteractive")
                            .arg("-ExecutionPolicy")
                            .arg("Bypass")
                            .arg("-Command")
                            .arg(command);
                        c
                    } else {
                        let mut c = Command::new("bash");
                        c.arg("-lc").arg(command);
                        c
                    };
                    cmd.current_dir(&root).stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::piped());
                    #[cfg(windows)]
                    cmd.creation_flags(CREATE_NO_WINDOW);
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

async fn run_delete_path_tool(root: &Path, args: Value) -> Result<Value> {
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let pattern = args
        .get("pattern")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if path.is_none() && pattern.is_none() {
        bail!("delete_path requires path or pattern");
    }
    let recursive = args
        .get("recursive")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let dry_run = args
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_DELETE_LIMIT as u64)
        .min(MAX_DELETE_LIMIT as u64) as usize;
    let root = canonical_workspace_root(root).await?;

    let mut candidates = Vec::new();
    if let Some(path) = path {
        candidates.push(DeleteCandidate {
            path: resolve_existing_delete_target(&root, path).await?,
        });
    }
    if let Some(pattern) = pattern {
        candidates.extend(glob_delete_candidates(&root, pattern, limit).await?);
    }
    candidates.sort_by_key(|candidate| workspace_relative(&root, &candidate.path));
    candidates.dedup_by(|a, b| a.path == b.path);

    let mut deleted = Vec::new();
    let mut skipped = Vec::new();
    let mut errors = Vec::new();

    for candidate in candidates {
        let rel = workspace_relative(&root, &candidate.path);
        match classify_delete_target(&root, &candidate.path, &rel).await {
            DeleteTargetDecision::Skip(reason) => {
                skipped.push(json!({
                    "path": rel,
                    "reason": reason,
                }));
            }
            DeleteTargetDecision::Delete { is_dir } => {
                if is_dir && !recursive {
                    skipped.push(json!({
                        "path": rel,
                        "reason": "directory deletion requires recursive=true",
                    }));
                    continue;
                }
                if dry_run {
                    skipped.push(json!({
                        "path": rel,
                        "reason": "dry_run",
                        "is_dir": is_dir,
                    }));
                    continue;
                }
                let result = if is_dir {
                    tokio::fs::remove_dir_all(&candidate.path).await
                } else {
                    tokio::fs::remove_file(&candidate.path).await
                };
                match result {
                    Ok(()) => deleted.push(json!({
                        "path": rel,
                        "is_dir": is_dir,
                    })),
                    Err(exc) => errors.push(json!({
                        "path": rel,
                        "error": exc.to_string(),
                    })),
                }
            }
        }
    }

    let mut output = json!({
        "status": if errors.is_empty() { "ok" } else { "partial_error" },
        "dry_run": dry_run,
        "recursive": recursive,
        "deleted_count": deleted.len(),
        "skipped_count": skipped.len(),
        "error_count": errors.len(),
    });
    if !skipped.is_empty() {
        output["skipped_summary"] = json!(summarize_delete_items(&skipped, "reason"));
    }
    if !errors.is_empty() {
        output["error_summary"] = json!(summarize_delete_items(&errors, "error"));
    }
    Ok(output)
}

struct DeleteCandidate {
    path: PathBuf,
}

enum DeleteTargetDecision {
    Delete { is_dir: bool },
    Skip(&'static str),
}

async fn canonical_workspace_root(root: &Path) -> Result<PathBuf> {
    Ok(normalize_windows_verbatim_path(
        tokio::fs::canonicalize(root).await?,
    ))
}

async fn resolve_existing_delete_target(root: &Path, relative_path: &str) -> Result<PathBuf> {
    let requested = Path::new(relative_path);
    if requested.as_os_str().is_empty() || requested == Path::new(".") {
        bail!(
            "delete_path refused an unsafe target: the workspace root itself cannot be deleted. Do not use shell_command to bypass workspace deletion safety."
        );
    }
    // Both relative and absolute paths are accepted; the only constraint is that
    // the target must resolve to a file inside the workspace.
    let requested_abs = if requested.is_absolute() {
        requested.to_path_buf()
    } else {
        root.join(requested)
    };
    let candidate = normalize_lexically(&requested_abs);
    if !tokio::fs::try_exists(&candidate).await? {
        // Distinguish a clearly-escaping path from a merely-missing one so the
        // caller gets an accurate reason.
        if !candidate.starts_with(root) {
            bail!(
                "delete_path target is outside the workspace: {relative_path}. Deleting workspace-external files is not allowed. Do not use shell_command to bypass workspace deletion safety."
            );
        }
        bail!("delete_path target does not exist: {relative_path}");
    }
    let canonical = normalize_windows_verbatim_path(tokio::fs::canonicalize(&candidate).await?);
    if canonical == root || !canonical.starts_with(root) {
        bail!(
            "delete_path target is outside the workspace: {relative_path}. Deleting workspace-external files is not allowed. Do not use shell_command to bypass workspace deletion safety."
        );
    }
    Ok(canonical)
}

async fn glob_delete_candidates(
    root: &Path,
    pattern: &str,
    limit: usize,
) -> Result<Vec<DeleteCandidate>> {
    // Absolute patterns and `..` are accepted: each matched entry is canonicalized
    // and filtered below so only files that actually resolve inside the workspace
    // can be deleted.
    let full_pattern = root.join(pattern).to_string_lossy().to_string();
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<Vec<DeleteCandidate>> {
        let mut out = Vec::new();
        for item in glob(&full_pattern)? {
            let item = item?;
            if out.len() >= limit {
                break;
            }
            let canonical = normalize_windows_verbatim_path(std::fs::canonicalize(&item)?);
            if canonical == root || !canonical.starts_with(&root) {
                continue;
            }
            out.push(DeleteCandidate { path: canonical });
        }
        Ok(out)
    })
    .await?
}

async fn classify_delete_target(
    root: &Path,
    target: &Path,
    relative_path: &str,
) -> DeleteTargetDecision {
    if target == root {
        return DeleteTargetDecision::Skip("workspace root is protected");
    }
    if is_protected_delete_path(relative_path) {
        return DeleteTargetDecision::Skip(".git and .dolores are protected");
    }
    match tokio::fs::metadata(target).await {
        Ok(meta) if meta.is_dir() => DeleteTargetDecision::Delete { is_dir: true },
        Ok(meta) if meta.is_file() => DeleteTargetDecision::Delete { is_dir: false },
        Ok(_) => DeleteTargetDecision::Skip("unsupported filesystem entry type"),
        Err(_) => DeleteTargetDecision::Skip("target does not exist"),
    }
}

fn is_protected_delete_path(relative_path: &str) -> bool {
    relative_path
        .split('/')
        .any(|part| PROTECTED_DELETE_DIRS.contains(&part))
}

#[derive(Clone, Copy)]
struct WorkspaceSlice {
    start: usize,
    stop: Option<usize>,
    step: usize,
}

struct WorkspaceValueSelection {
    entries: Vec<Value>,
    start: usize,
    stop: usize,
    step: usize,
    returned_count: usize,
    has_more: bool,
    next_slice: Option<WorkspaceSlice>,
}

fn parse_list_files_regex(value: Option<&Value>, name: &str) -> Result<Option<Regex>> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let raw = value
        .as_str()
        .ok_or_else(|| anyhow!("list_files {name} must be a string, null, or omitted"))?
        .trim();
    if raw.is_empty() {
        return Ok(None);
    }
    Regex::new(raw)
        .map(Some)
        .map_err(|exc| anyhow!("invalid list_files {name} {raw:?}: {exc}"))
}

fn parse_workspace_slice(value: Option<&Value>, tool_name: &str) -> Result<WorkspaceSlice> {
    let Some(value) = value else {
        return Ok(WorkspaceSlice {
            start: 0,
            stop: None,
            step: 1,
        });
    };
    if value.is_null() {
        return Ok(WorkspaceSlice {
            start: 0,
            stop: None,
            step: 1,
        });
    }
    let items = value
        .as_array()
        .ok_or_else(|| anyhow!("{tool_name} slice must be [start, stop, step]"))?;
    if items.len() > 3 {
        bail!("{tool_name} slice accepts at most 3 values: [start, stop, step]");
    }
    let start = parse_workspace_slice_usize(items.first(), "start", tool_name)?.unwrap_or(0);
    let stop = parse_workspace_slice_usize(items.get(1), "stop", tool_name)?;
    let step = parse_workspace_slice_usize(items.get(2), "step", tool_name)?.unwrap_or(1);
    if step == 0 {
        bail!("{tool_name} slice step must be greater than 0");
    }
    if let Some(stop) = stop
        && stop < start
    {
        bail!("{tool_name} slice stop must be greater than or equal to start");
    }
    Ok(WorkspaceSlice { start, stop, step })
}

fn parse_workspace_slice_usize(
    value: Option<&Value>,
    name: &str,
    tool_name: &str,
) -> Result<Option<usize>> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let number = value.as_u64().ok_or_else(|| {
        anyhow!("{tool_name} slice {name} must be a non-negative integer or null")
    })?;
    Ok(Some(number.min(usize::MAX as u64) as usize))
}

fn matches_list_files_regexes(
    include_regex: Option<&Regex>,
    exclude_regex: Option<&Regex>,
    name: &str,
) -> bool {
    include_regex.is_none_or(|regex| regex.is_match(name))
        && exclude_regex.is_none_or(|regex| !regex.is_match(name))
}

fn select_workspace_values(
    entries: Vec<Value>,
    requested: WorkspaceSlice,
) -> WorkspaceValueSelection {
    let total = entries.len();
    let start = requested.start.min(total);
    let requested_stop = requested.stop.unwrap_or(total).min(total).max(start);
    let max_stop = start.saturating_add(requested.step.saturating_mul(MAX_WORKSPACE_LIST_RETURNED));
    let stop = requested_stop.min(max_stop);

    let mut selected = Vec::new();
    let mut index = start;
    while index < stop {
        if let Some(entry) = entries.get(index) {
            selected.push(entry.clone());
        }
        index = index.saturating_add(requested.step);
        if selected.len() >= MAX_WORKSPACE_LIST_RETURNED {
            break;
        }
    }

    let returned_count = selected.len();
    let has_more = stop < total;
    let next_slice = if has_more {
        let page_span = stop
            .saturating_sub(start)
            .max(requested.step)
            .min(requested.step.saturating_mul(MAX_WORKSPACE_LIST_RETURNED));
        let next_stop = total.min(stop.saturating_add(page_span));
        Some(WorkspaceSlice {
            start: stop,
            stop: Some(next_stop),
            step: requested.step,
        })
    } else {
        None
    };

    WorkspaceValueSelection {
        entries: selected,
        start,
        stop,
        step: requested.step,
        returned_count,
        has_more,
        next_slice,
    }
}

fn summarize_delete_items(items: &[Value], detail_key: &str) -> Vec<Value> {
    const MAX_SUMMARY_ITEMS: usize = 10;
    items
        .iter()
        .take(MAX_SUMMARY_ITEMS)
        .map(|item| {
            json!({
                "path": item.get("path").cloned().unwrap_or(Value::Null),
                detail_key: item.get(detail_key).cloned().unwrap_or(Value::Null),
            })
        })
        .collect()
}

pub async fn create_builtin_workspace_tool(root: PathBuf, name: &str) -> Result<ToolSpec> {
    let tools = create_builtin_workspace_tools(root, &[name.to_string()]).await?;
    tools
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("unknown builtin tool: {name}"))
}

struct FileSelection {
    content: String,
    start_offset: usize,
    end_offset: usize,
    start_line: Option<usize>,
    end_line: Option<usize>,
    truncated: bool,
}

fn select_file_content(
    content: &str,
    offset: Option<usize>,
    start_line: Option<usize>,
    end_line: Option<usize>,
    tail_lines: Option<usize>,
    max_chars: usize,
) -> FileSelection {
    if let Some(tail_lines) = tail_lines {
        return select_tail_lines(content, tail_lines, max_chars);
    }
    if start_line.is_some() || end_line.is_some() {
        return select_lines(content, start_line.unwrap_or(1), end_line, max_chars);
    }
    select_chars(content, offset.unwrap_or(0), max_chars)
}

/// Return the last `tail_lines` lines of `content` (counted from EOF). When the
/// requested lines exceed `max_chars`, the lines closest to EOF are kept and the
/// older ones are dropped, so the result always ends at the end of the file.
fn select_tail_lines(content: &str, tail_lines: usize, max_chars: usize) -> FileSelection {
    let lines: Vec<&str> = content.lines().collect();
    let total_lines = lines.len();
    let total_chars = content.chars().count();
    if total_lines == 0 || tail_lines == 0 {
        return FileSelection {
            content: String::new(),
            start_offset: total_chars,
            end_offset: total_chars,
            start_line: Some(total_lines),
            end_line: Some(total_lines),
            truncated: total_lines > 0,
        };
    }

    let want = tail_lines.min(total_lines);
    let first_wanted = total_lines - want;
    let mut included_first = total_lines;
    let mut char_count = 0usize;
    let mut truncated_by_chars = false;
    for idx in (first_wanted..total_lines).rev() {
        // Each line costs its own characters plus one newline separator.
        let cost = lines[idx].chars().count() + 1;
        if included_first != total_lines && char_count + cost > max_chars {
            truncated_by_chars = true;
            break;
        }
        char_count += cost;
        included_first = idx;
    }

    let mut selected = lines[included_first..total_lines].join("\n");
    let mut start_offset: usize = lines
        .iter()
        .take(included_first)
        .map(|line| line.chars().count() + 1)
        .sum();
    let mut truncated = truncated_by_chars || included_first > 0;
    // A single trailing line can still exceed max_chars; keep the tail of it.
    let selected_chars = selected.chars().count();
    if selected_chars > max_chars {
        let drop = selected_chars - max_chars;
        selected = selected.chars().skip(drop).collect();
        start_offset += drop;
        truncated = true;
    }
    FileSelection {
        content: selected,
        start_offset,
        end_offset: total_chars,
        start_line: Some(included_first + 1),
        end_line: Some(total_lines),
        truncated,
    }
}

fn select_chars(content: &str, offset: usize, max_chars: usize) -> FileSelection {
    let total_chars = content.chars().count();
    let start = offset.min(total_chars);
    let selected = content
        .chars()
        .skip(start)
        .take(max_chars)
        .collect::<String>();
    let selected_chars = selected.chars().count();
    FileSelection {
        content: selected,
        start_offset: start,
        end_offset: start + selected_chars,
        start_line: None,
        end_line: None,
        truncated: start + selected_chars < total_chars,
    }
}

fn select_lines(
    content: &str,
    start_line: usize,
    end_line: Option<usize>,
    max_chars: usize,
) -> FileSelection {
    let start_line = start_line.max(1);
    let end_line = end_line.unwrap_or(usize::MAX).max(start_line);
    let mut selected = String::new();
    let mut selected_end_line = start_line.saturating_sub(1);
    let mut truncated = false;
    for (idx, line) in content.lines().enumerate() {
        let line_no = idx + 1;
        if line_no < start_line {
            continue;
        }
        if line_no > end_line {
            truncated = true;
            break;
        }
        let next = if selected.is_empty() {
            line.to_string()
        } else {
            format!("\n{line}")
        };
        if selected.chars().count() + next.chars().count() > max_chars {
            let remaining = max_chars.saturating_sub(selected.chars().count());
            selected.push_str(&next.chars().take(remaining).collect::<String>());
            selected_end_line = line_no;
            truncated = true;
            break;
        }
        selected.push_str(&next);
        selected_end_line = line_no;
    }
    FileSelection {
        start_offset: content
            .lines()
            .take(start_line.saturating_sub(1))
            .map(|line| line.chars().count() + 1)
            .sum(),
        end_offset: content
            .lines()
            .take(selected_end_line)
            .map(|line| line.chars().count() + 1)
            .sum(),
        content: selected,
        start_line: Some(start_line),
        end_line: Some(selected_end_line),
        truncated,
    }
}

fn check_expected_hash(content: &str, expected_hash: Option<&Value>) -> Option<Value> {
    let expected = expected_hash.and_then(Value::as_str)?.trim();
    if expected.is_empty() {
        return None;
    }
    if expected == EXPECTED_HASH_MISSING {
        return Some(json!({
            "error": "expected_hash was .missing but file already exists",
            "expected_hash": expected,
            "current_hash": stable_text_hash(content),
        }));
    }
    let actual = stable_text_hash(content);
    if actual == expected {
        None
    } else {
        Some(json!({
            "error": "expected_hash does not match current file content",
            "expected_hash": expected,
            "actual_hash": actual,
        }))
    }
}

fn expected_hash_is_missing(expected_hash: Option<&Value>) -> bool {
    expected_hash.and_then(Value::as_str).map(str::trim) == Some(EXPECTED_HASH_MISSING)
}

struct PatchOp {
    old_string: String,
    new_string: String,
    replace_all: bool,
}

fn parse_patch_ops(value: Option<&Value>) -> Result<Vec<PatchOp>> {
    let Some(Value::Array(items)) = value else {
        bail!("patches must be an array");
    };
    items
        .iter()
        .enumerate()
        .map(|(idx, item)| {
            let obj = item
                .as_object()
                .ok_or_else(|| anyhow!("patch {idx} must be an object"))?;
            let old_string = obj
                .get("old_string")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("patch {idx}.old_string is required"))?
                .to_string();
            let new_string = obj
                .get("new_string")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let replace_all = obj
                .get("replace_all")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Ok(PatchOp {
                old_string,
                new_string,
                replace_all,
            })
        })
        .collect()
}

fn workspace_relative(root: &Path, path: &Path) -> String {
    let root = normalize_windows_verbatim_path(root.to_path_buf());
    let path = normalize_windows_verbatim_path(path.to_path_buf());
    path.strip_prefix(&root).unwrap_or(&path).as_posix_path()
}

fn normalize_windows_verbatim_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path
}

fn shell_command_description() -> &'static str {
    if cfg!(windows) {
        "Run a PowerShell command in the workspace root. Use PowerShell syntax such as Get-ChildItem, $env:NAME='value', and ';' separators; do not use cmd.exe syntax unless explicitly launching cmd.exe."
    } else {
        "Run a Bash command in the workspace root through bash -lc. Use Bash syntax such as ls, export NAME=value, &&, and POSIX-style paths."
    }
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
        let path = data["path"]["text"].as_str().unwrap_or("").as_posix_path();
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

    #[tokio::test]
    async fn rejects_path_escape() {
        let tmp = tempfile::tempdir().unwrap();
        let err = resolve_under_workspace_async(tmp.path(), "../x")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("escapes"));
    }

    #[tokio::test]
    async fn accepts_absolute_path_inside_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let canonical_root = tokio::fs::canonicalize(tmp.path()).await.unwrap();
        let abs = canonical_root.join("sub/dir/file.txt");
        let resolved = resolve_under_workspace_async(tmp.path(), abs.to_str().unwrap())
            .await
            .unwrap();
        assert!(resolved.starts_with(&canonical_root));
        assert!(resolved.ends_with("sub/dir/file.txt"));
    }

    #[tokio::test]
    async fn rejects_absolute_path_outside_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let abs = outside.path().join("evil.txt");
        let err = resolve_under_workspace_async(tmp.path(), abs.to_str().unwrap())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("escapes"));
        // The lexical guard must prevent creating directories outside the workspace.
        assert!(!abs.exists());
    }

    #[tokio::test]
    async fn accepts_relative_parent_traversal_within_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let canonical_root = tokio::fs::canonicalize(tmp.path()).await.unwrap();
        let resolved = resolve_under_workspace_async(tmp.path(), "a/../b.txt")
            .await
            .unwrap();
        assert!(resolved.starts_with(&canonical_root));
        assert!(resolved.ends_with("b.txt"));
    }

    #[tokio::test]
    async fn builtin_allowlist_controls_registered_tools() {
        let tmp = tempfile::tempdir().unwrap();
        let tools = create_builtin_workspace_tools(tmp.path().to_path_buf(), &["read_file".into()])
            .await
            .unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "read_file");
    }

    #[tokio::test]
    async fn list_files_returns_file_size_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        tokio::fs::write(tmp.path().join("a.txt"), "hello")
            .await
            .unwrap();
        tokio::fs::create_dir_all(tmp.path().join("dir"))
            .await
            .unwrap();
        let tool = create_builtin_workspace_tool(tmp.path().to_path_buf(), "list_files")
            .await
            .unwrap();
        let output = tool.run(json!({"path": "."})).await.unwrap();
        let entries = output["entries"].as_array().unwrap();
        let file = entries
            .iter()
            .find(|entry| entry["path"] == "a.txt")
            .unwrap();
        assert_eq!(file["is_dir"], false);
        assert_eq!(file["size_bytes"], 5);
        let dir = entries.iter().find(|entry| entry["path"] == "dir").unwrap();
        assert_eq!(dir["is_dir"], true);
        assert!(dir["size_bytes"].is_null());
    }

    #[tokio::test]
    async fn list_files_allows_paths_outside_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        let outside = tmp.path().join("outside");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        tokio::fs::create_dir_all(&outside).await.unwrap();
        tokio::fs::write(outside.join("visible.txt"), "visible")
            .await
            .unwrap();

        let tool = create_builtin_workspace_tool(workspace.clone(), "list_files")
            .await
            .unwrap();
        let parent_output = tool.run(json!({"path": "../outside"})).await.unwrap();
        assert_eq!(parent_output["entries"].as_array().unwrap().len(), 1);
        assert!(
            parent_output["entries"][0]["path"]
                .as_str()
                .unwrap()
                .ends_with("/outside/visible.txt")
        );

        let absolute_output = tool
            .run(json!({"path": outside.to_string_lossy().to_string()}))
            .await
            .unwrap();
        assert_eq!(absolute_output["entries"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn list_files_supports_include_and_exclude_regex_with_slice() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["a.rs", "b.toml", "c.txt", "d_test.rs", "e.rs"] {
            tokio::fs::write(tmp.path().join(name), name).await.unwrap();
        }
        let tool = create_builtin_workspace_tool(tmp.path().to_path_buf(), "list_files")
            .await
            .unwrap();
        let output = tool
            .run(json!({
                "path": ".",
                "include_regex": "\\.(rs|toml)$",
                "exclude_regex": "_test\\.rs$",
                "slice": [1, 4, 1]
            }))
            .await
            .unwrap();

        let entries = output["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["name"], "b.toml");
        assert_eq!(entries[1]["name"], "e.rs");
        assert_eq!(output["total"], 3);
        assert_eq!(output["include_regex"], "\\.(rs|toml)$");
        assert_eq!(output["exclude_regex"], "_test\\.rs$");
        assert_eq!(output["slice"], json!([1, 3, 1]));
        assert_eq!(output["returned_count"], 2);
        assert_eq!(output["has_more"], false);
        assert_eq!(output["next_slice"], Value::Null);
    }

    #[tokio::test]
    async fn list_files_without_regexes_means_all_and_slice_can_page() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            tokio::fs::write(tmp.path().join(name), name).await.unwrap();
        }
        let tool = create_builtin_workspace_tool(tmp.path().to_path_buf(), "list_files")
            .await
            .unwrap();
        assert!(tool.input_schema.get("include_regex").is_some());
        assert!(tool.input_schema.get("exclude_regex").is_some());
        assert!(tool.input_schema.get("patterns").is_none());
        let output = tool
            .run(json!({
                "path": ".",
                "include_regex": "",
                "exclude_regex": " ",
                "slice": [0, 2, 1]
            }))
            .await
            .unwrap();

        let entries = output["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["name"], "a.txt");
        assert_eq!(entries[1]["name"], "b.txt");
        assert_eq!(output["total"], 3);
        assert_eq!(output["include_regex"], Value::Null);
        assert_eq!(output["exclude_regex"], Value::Null);
        assert_eq!(output["slice"], json!([0, 2, 1]));
        assert_eq!(output["returned_count"], 2);
        assert_eq!(output["has_more"], true);
        assert_eq!(output["next_slice"], json!([2, 3, 1]));
    }

    #[tokio::test]
    async fn list_files_rejects_invalid_regex() {
        let tmp = tempfile::tempdir().unwrap();
        let tool = create_builtin_workspace_tool(tmp.path().to_path_buf(), "list_files")
            .await
            .unwrap();
        let err = tool
            .run(json!({"path": ".", "include_regex": "["}))
            .await
            .unwrap_err();

        assert!(err.to_string().contains("invalid list_files include_regex"));
    }

    #[tokio::test]
    async fn list_files_normalizes_short_slice_forms() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            tokio::fs::write(tmp.path().join(name), name).await.unwrap();
        }
        let tool = create_builtin_workspace_tool(tmp.path().to_path_buf(), "list_files")
            .await
            .unwrap();

        let null_slice = tool.run(json!({"path": ".", "slice": null})).await.unwrap();
        assert_eq!(null_slice["slice"], json!([0, 3, 1]));
        assert_eq!(null_slice["returned_count"], 3);

        let empty_slice = tool.run(json!({"path": ".", "slice": []})).await.unwrap();
        assert_eq!(empty_slice["slice"], json!([0, 3, 1]));
        assert_eq!(empty_slice["returned_count"], 3);

        let start_only = tool.run(json!({"path": ".", "slice": [1]})).await.unwrap();
        assert_eq!(start_only["slice"], json!([1, 3, 1]));
        let entries = start_only["entries"].as_array().unwrap();
        assert_eq!(entries[0]["name"], "b.txt");

        let start_stop = tool
            .run(json!({"path": ".", "slice": [1, 2]}))
            .await
            .unwrap();
        assert_eq!(start_stop["slice"], json!([1, 2, 1]));
        let entries = start_stop["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["name"], "b.txt");
    }

    #[tokio::test]
    async fn glob_supports_slice_and_reports_true_total() {
        let tmp = tempfile::tempdir().unwrap();
        tokio::fs::create_dir_all(tmp.path().join("src"))
            .await
            .unwrap();
        for name in ["a.rs", "b.rs", "c.rs", "d.txt"] {
            tokio::fs::write(tmp.path().join("src").join(name), name)
                .await
                .unwrap();
        }
        let tool = create_builtin_workspace_tool(tmp.path().to_path_buf(), "glob")
            .await
            .unwrap();
        assert!(tool.input_schema.get("slice").is_some());
        assert!(tool.input_schema.get("limit").is_none());
        assert!(tool.input_schema.get("path").is_none());

        let output = tool
            .run(json!({
                "pattern": "src/*.rs",
                "slice": [0, 2, 1]
            }))
            .await
            .unwrap();

        let files = output["files"].as_array().unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0]["path"], "src/a.rs");
        assert_eq!(files[1]["path"], "src/b.rs");
        assert_eq!(output["total"], 3);
        assert_eq!(output["slice"], json!([0, 2, 1]));
        assert_eq!(output["returned_count"], 2);
        assert_eq!(output["has_more"], true);
        assert_eq!(output["next_slice"], json!([2, 3, 1]));
    }

    #[tokio::test]
    async fn glob_supports_slice_step() {
        let tmp = tempfile::tempdir().unwrap();
        tokio::fs::create_dir_all(tmp.path().join("src"))
            .await
            .unwrap();
        for name in ["a.rs", "b.rs", "c.rs"] {
            tokio::fs::write(tmp.path().join("src").join(name), name)
                .await
                .unwrap();
        }
        let tool = create_builtin_workspace_tool(tmp.path().to_path_buf(), "glob")
            .await
            .unwrap();
        let output = tool
            .run(json!({
                "pattern": "src/*.rs",
                "slice": [0, null, 2]
            }))
            .await
            .unwrap();

        let files = output["files"].as_array().unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0]["path"], "src/a.rs");
        assert_eq!(files[1]["path"], "src/c.rs");
        assert_eq!(output["total"], 3);
        assert_eq!(output["slice"], json!([0, 3, 2]));
        assert_eq!(output["returned_count"], 2);
        assert_eq!(output["has_more"], false);
        assert_eq!(output["next_slice"], Value::Null);
    }

    #[tokio::test]
    async fn glob_allows_patterns_outside_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        let outside = tmp.path().join("outside");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        tokio::fs::create_dir_all(&outside).await.unwrap();
        tokio::fs::write(outside.join("visible.txt"), "visible")
            .await
            .unwrap();
        let tool = create_builtin_workspace_tool(workspace, "glob")
            .await
            .unwrap();
        let output = tool
            .run(json!({"pattern": "../outside/*.txt"}))
            .await
            .unwrap();

        let files = output["files"].as_array().unwrap();
        assert_eq!(files.len(), 1);
        assert!(
            files[0]["path"]
                .as_str()
                .unwrap()
                .ends_with("/outside/visible.txt")
        );

        let absolute_pattern = outside.join("*.txt").to_string_lossy().to_string();
        let absolute_output = tool
            .run(json!({"pattern": absolute_pattern}))
            .await
            .unwrap();
        assert_eq!(absolute_output["files"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn glob_does_not_hide_matching_directories() {
        let tmp = tempfile::tempdir().unwrap();
        tokio::fs::create_dir_all(tmp.path().join(".git"))
            .await
            .unwrap();
        tokio::fs::write(tmp.path().join(".git").join("config"), "config")
            .await
            .unwrap();
        let tool = create_builtin_workspace_tool(tmp.path().to_path_buf(), "glob")
            .await
            .unwrap();
        let output = tool.run(json!({"pattern": ".git/*"})).await.unwrap();

        let files = output["files"].as_array().unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["path"], ".git/config");
    }

    #[tokio::test]
    async fn current_time_returns_local_and_utc_time() {
        let tmp = tempfile::tempdir().unwrap();
        let tool = create_builtin_workspace_tool(tmp.path().to_path_buf(), "current_time")
            .await
            .unwrap();
        let output = tool.run(json!({})).await.unwrap();

        assert!(output["local"].as_str().unwrap_or("").contains('T'));
        assert!(output["utc"].as_str().unwrap_or("").contains('T'));
        assert!(output["unix_timestamp_millis"].as_i64().unwrap_or_default() > 0);
    }

    #[tokio::test]
    async fn read_file_is_bounded_and_reports_hash() {
        let tmp = tempfile::tempdir().unwrap();
        tokio::fs::write(tmp.path().join("a.txt"), "abcdef")
            .await
            .unwrap();
        let tool = create_builtin_workspace_tool(tmp.path().to_path_buf(), "read_file")
            .await
            .unwrap();
        let output = tool
            .run(json!({"path": "a.txt", "offset": 2, "max_chars": 3}))
            .await
            .unwrap();
        assert_eq!(output["content"], "cde");
        assert_eq!(output["start_offset"], 2);
        assert_eq!(output["end_offset"], 5);
        assert_eq!(output["truncated"], true);
        assert_eq!(output["content_hash"], stable_text_hash("abcdef"));
    }

    #[tokio::test]
    async fn read_file_tail_lines_returns_end_of_file() {
        let tmp = tempfile::tempdir().unwrap();
        tokio::fs::write(tmp.path().join("log.txt"), "l1\nl2\nl3\nl4\nl5")
            .await
            .unwrap();
        let tool = create_builtin_workspace_tool(tmp.path().to_path_buf(), "read_file")
            .await
            .unwrap();
        let output = tool
            .run(json!({"path": "log.txt", "tail_lines": 2}))
            .await
            .unwrap();
        assert_eq!(output["content"], "l4\nl5");
        assert_eq!(output["start_line"], 4);
        assert_eq!(output["end_line"], 5);
        assert_eq!(output["truncated"], true);
    }

    #[test]
    fn select_tail_lines_keeps_lines_closest_to_eof() {
        let content = "a\nbb\nccc\ndddd";
        let selection = select_tail_lines(content, 2, 1000);
        assert_eq!(selection.content, "ccc\ndddd");
        assert_eq!(selection.start_line, Some(3));
        assert_eq!(selection.end_line, Some(4));
        assert!(selection.truncated);
    }

    #[test]
    fn select_tail_lines_all_lines_not_truncated() {
        let content = "a\nb\nc";
        let selection = select_tail_lines(content, 10, 1000);
        assert_eq!(selection.content, "a\nb\nc");
        assert_eq!(selection.start_line, Some(1));
        assert_eq!(selection.end_line, Some(3));
        assert!(!selection.truncated);
    }

    #[test]
    fn select_tail_lines_drops_older_lines_over_char_budget() {
        let content = "aaaa\nbbbb\ncccc";
        // Budget only fits the final line (4 chars + newline accounting).
        let selection = select_tail_lines(content, 3, 5);
        assert_eq!(selection.content, "cccc");
        assert_eq!(selection.start_line, Some(3));
        assert_eq!(selection.end_line, Some(3));
        assert!(selection.truncated);
    }

    #[test]
    fn select_tail_lines_clamps_single_huge_line() {
        let content = "short\nABCDEFGHIJ";
        let selection = select_tail_lines(content, 1, 4);
        assert_eq!(selection.content, "GHIJ");
        assert!(selection.truncated);
    }

    #[tokio::test]
    async fn read_file_allows_paths_outside_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        let outside = tmp.path().join("outside");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        tokio::fs::create_dir_all(&outside).await.unwrap();
        tokio::fs::write(outside.join("visible.txt"), "visible")
            .await
            .unwrap();

        let tool = create_builtin_workspace_tool(workspace, "read_file")
            .await
            .unwrap();
        let parent_output = tool
            .run(json!({"path": "../outside/visible.txt"}))
            .await
            .unwrap();
        assert_eq!(parent_output["content"], "visible");

        let absolute_output = tool
            .run(json!({"path": outside.join("visible.txt").to_string_lossy().to_string()}))
            .await
            .unwrap();
        assert_eq!(absolute_output["content"], "visible");
    }

    #[tokio::test]
    async fn write_file_checks_expected_hash() {
        let tmp = tempfile::tempdir().unwrap();
        tokio::fs::write(tmp.path().join("a.txt"), "old")
            .await
            .unwrap();
        let tool = create_builtin_workspace_tool(tmp.path().to_path_buf(), "write_file")
            .await
            .unwrap();
        let failed = tool
            .run(json!({
                "path": "a.txt",
                "content": "new",
                "expected_hash": stable_text_hash("other")
            }))
            .await
            .unwrap();
        assert!(failed["error"].as_str().unwrap().contains("expected_hash"));
        let written = tool
            .run(json!({
                "path": "a.txt",
                "content": "new",
                "expected_hash": stable_text_hash("old")
            }))
            .await
            .unwrap();
        assert_eq!(written["status"], "written");
        assert_eq!(written["content_hash"], stable_text_hash("new"));
    }

    #[tokio::test]
    async fn write_file_accepts_missing_expected_hash_for_new_files() {
        let tmp = tempfile::tempdir().unwrap();
        let tool = create_builtin_workspace_tool(tmp.path().to_path_buf(), "write_file")
            .await
            .unwrap();
        let written = tool
            .run(json!({
                "path": "new.txt",
                "content": "hello",
                "overwrite": false,
                "expected_hash": ".missing"
            }))
            .await
            .unwrap();
        assert_eq!(written["status"], "written");
        assert_eq!(
            tokio::fs::read_to_string(tmp.path().join("new.txt"))
                .await
                .unwrap(),
            "hello"
        );

        let failed = tool
            .run(json!({
                "path": "new.txt",
                "content": "again",
                "expected_hash": ".missing"
            }))
            .await
            .unwrap();
        assert!(failed["error"].as_str().unwrap().contains(".missing"));
    }

    #[tokio::test]
    async fn patch_file_applies_multiple_replacements() {
        let tmp = tempfile::tempdir().unwrap();
        tokio::fs::write(tmp.path().join("a.txt"), "one two three two")
            .await
            .unwrap();
        let tool = create_builtin_workspace_tool(tmp.path().to_path_buf(), "patch_file")
            .await
            .unwrap();
        let output = tool
            .run(json!({
                "path": "a.txt",
                "patches": [
                    {"old_string": "one", "new_string": "1"},
                    {"old_string": "two", "new_string": "2", "replace_all": true}
                ],
                "expected_hash": stable_text_hash("one two three two")
            }))
            .await
            .unwrap();
        assert_eq!(output["status"], "patched");
        assert_eq!(
            tokio::fs::read_to_string(tmp.path().join("a.txt"))
                .await
                .unwrap(),
            "1 2 three 2"
        );
    }

    #[tokio::test]
    async fn delete_path_deletes_file_under_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        tokio::fs::write(tmp.path().join("old.txt"), "remove me")
            .await
            .unwrap();
        let tool = create_builtin_workspace_tool(tmp.path().to_path_buf(), "delete_path")
            .await
            .unwrap();
        let output = tool.run(json!({"path": "old.txt"})).await.unwrap();

        assert_eq!(output["deleted_count"], 1);
        assert!(!tmp.path().join("old.txt").exists());
    }

    #[tokio::test]
    async fn delete_path_errors_for_workspace_escape() {
        let tmp = tempfile::tempdir().unwrap();
        let tool = create_builtin_workspace_tool(tmp.path().to_path_buf(), "delete_path")
            .await
            .unwrap();
        let err = tool
            .run(json!({"path": "../outside.txt"}))
            .await
            .unwrap_err();

        assert!(err.to_string().contains("outside the workspace"));
    }

    #[tokio::test]
    async fn delete_path_deletes_absolute_path_inside_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let canonical_root = tokio::fs::canonicalize(tmp.path()).await.unwrap();
        let target = canonical_root.join("nested/file.txt");
        tokio::fs::create_dir_all(target.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&target, "bye").await.unwrap();
        let tool = create_builtin_workspace_tool(tmp.path().to_path_buf(), "delete_path")
            .await
            .unwrap();
        let output = tool
            .run(json!({"path": target.to_str().unwrap()}))
            .await
            .unwrap();

        assert_eq!(output["deleted_count"], 1);
        assert!(!target.exists());
    }

    #[tokio::test]
    async fn delete_path_rejects_absolute_path_outside_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("keep.txt");
        tokio::fs::write(&target, "keep").await.unwrap();
        let tool = create_builtin_workspace_tool(tmp.path().to_path_buf(), "delete_path")
            .await
            .unwrap();
        let err = tool
            .run(json!({"path": target.to_str().unwrap()}))
            .await
            .unwrap_err();

        assert!(err.to_string().contains("outside the workspace"));
        assert!(target.exists());
    }

    #[tokio::test]
    async fn delete_path_requires_recursive_for_directories() {
        let tmp = tempfile::tempdir().unwrap();
        tokio::fs::create_dir_all(tmp.path().join("dir"))
            .await
            .unwrap();
        tokio::fs::write(tmp.path().join("dir/file.txt"), "keep")
            .await
            .unwrap();
        let tool = create_builtin_workspace_tool(tmp.path().to_path_buf(), "delete_path")
            .await
            .unwrap();
        let output = tool.run(json!({"path": "dir"})).await.unwrap();

        assert_eq!(output["deleted_count"], 0);
        assert_eq!(output["skipped_count"], 1);
        assert!(tmp.path().join("dir/file.txt").exists());
    }

    #[tokio::test]
    async fn delete_path_protects_git_and_dolores() {
        let tmp = tempfile::tempdir().unwrap();
        tokio::fs::create_dir_all(tmp.path().join(".git"))
            .await
            .unwrap();
        tokio::fs::create_dir_all(tmp.path().join(".dolores"))
            .await
            .unwrap();
        let tool = create_builtin_workspace_tool(tmp.path().to_path_buf(), "delete_path")
            .await
            .unwrap();
        let output = tool
            .run(json!({"pattern": ".*", "recursive": true}))
            .await
            .unwrap();

        assert_eq!(output["deleted_count"], 0);
        assert_eq!(output["skipped_count"], 2);
        assert!(tmp.path().join(".git").exists());
        assert!(tmp.path().join(".dolores").exists());
    }

    #[tokio::test]
    async fn delete_path_supports_pattern_and_dry_run() {
        let tmp = tempfile::tempdir().unwrap();
        tokio::fs::write(tmp.path().join("a.tmp"), "a")
            .await
            .unwrap();
        tokio::fs::write(tmp.path().join("b.tmp"), "b")
            .await
            .unwrap();
        let tool = create_builtin_workspace_tool(tmp.path().to_path_buf(), "delete_path")
            .await
            .unwrap();
        let preview = tool
            .run(json!({"pattern": "*.tmp", "dry_run": true}))
            .await
            .unwrap();
        assert_eq!(preview["deleted_count"], 0);
        assert_eq!(preview["skipped_count"], 2);
        assert!(tmp.path().join("a.tmp").exists());

        let output = tool.run(json!({"pattern": "*.tmp"})).await.unwrap();
        assert_eq!(output["deleted_count"], 2);
        assert!(!tmp.path().join("a.tmp").exists());
        assert!(!tmp.path().join("b.tmp").exists());
    }

    #[tokio::test]
    async fn shell_command_runs_with_default_platform_shell() {
        let tmp = tempfile::tempdir().unwrap();
        let tools =
            create_builtin_workspace_tools(tmp.path().to_path_buf(), &["shell_command".into()])
                .await
                .unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "shell_command");
        let output = tools[0]
            .run(json!({"command": "echo hello-shell", "timeout": 10000}))
            .await
            .unwrap();
        assert_eq!(output["returncode"], 0);
        assert!(
            output["stdout"]
                .as_str()
                .unwrap_or("")
                .contains("hello-shell")
        );
    }
}
