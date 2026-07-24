use super::utils::{
    matches_list_files_regexes, parse_list_files_regex, parse_workspace_slice,
    select_workspace_values,
};
use crate::tools::core::error::ToolError;
use crate::tools::core::handler::{SideEffect, ToolHandler, ToolSchema};
use crate::tools::core::workspace_relative;
use crate::tools::{ToolHandlerOutput, ToolInvocationContext, core};
use async_trait::async_trait;
use regex::Regex;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub const NAME: &'static str = "list_files";
pub fn make(root: impl AsRef<Path>) -> Box<dyn ToolHandler> {
    Box::new(ListFiles {
        root: root.as_ref().to_path_buf(),
    })
}

pub struct ListFiles {
    root: PathBuf,
}

#[async_trait]
impl ToolHandler for ListFiles {
    fn name(&self) -> &str {
        NAME
    }

    fn aliases(&self) -> &'static [&'static str] {
        &[]
    }

    fn toolset(&self) -> &'static str {
        "base"
    }

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: NAME.to_string(),
            description: "List direct children of one directory. Relative paths resolve from the workspace; absolute paths and parent-directory traversal are allowed because this tool is read-only. Prefer this over glob when browsing a known directory or filtering its immediate children by name regex. Returns file size metadata.".to_string(),
            parameters: json!({
                "path": "string -- directory path; relative paths resolve from the workspace, absolute paths are allowed (default: '.')",
                "include_regex": "string optional -- include direct child names matched by this regex; null or empty means all",
                "exclude_regex": "string optional -- exclude direct child names matched by this regex; null or empty means none",
                "include_hidden": "boolean optional -- include dotfiles",
                "slice": "array optional -- [start, stop, step] over filtered sorted entries; null/[]/[start]/[start, stop] are normalized; stop may be null; max returned entries is clamped internally"
            }),
            strict: None,
        }
    }

    async fn execute(
        &self,
        args: Value,
        _ctx: &ToolInvocationContext,
    ) -> Result<ToolHandlerOutput, ToolError> {
        Ok(ToolHandlerOutput::Json(
            list_files_impl(self.root.clone(), args).await?,
        ))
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

    fn path_arguments(&self) -> &'static [&'static str] {
        &["path"]
    }

    fn emoji(&self) -> &'static str {
        "📁"
    }
}

async fn list_files_impl(root: PathBuf, args: Value) -> anyhow::Result<Value> {
    let rel = args.get("path").and_then(Value::as_str).unwrap_or(".");
    let include_regex = parse_list_files_regex(args.get("include_regex"), "include_regex")?;
    let exclude_regex = parse_list_files_regex(args.get("exclude_regex"), "exclude_regex")?;
    let include_hidden = args
        .get("include_hidden")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let requested_slice = parse_workspace_slice(args.get("slice"), "list_files")?;
    let dir = core::resolve_read_path(&root, rel);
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
        if !matches_list_files_regexes(include_regex.as_ref(), exclude_regex.as_ref(), &name) {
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
