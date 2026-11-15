use crate::tools::core::error::ToolError;
use crate::tools::core::handler::{SideEffect, ToolSchema};
use crate::tools::{Invocation, ToolOutput};
use crate::utils::text::stable_text_hash;
use anyhow::anyhow;
use async_trait::async_trait;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const DEFAULT_READ_MAX_CHARS: usize = 12_000;
const MAX_READ_CHARS: usize = 64_000;

struct FileSelection {
    content: String,
    start_offset: usize,
    end_offset: usize,
    start_line: Option<usize>,
    end_line: Option<usize>,
    truncated: bool,
}
pub const NAME: &'static str = "read_file";
pub fn make(root: impl AsRef<Path>) -> crate::tools::Tool {
    (ReadFile {
        root: root.as_ref().to_path_buf(),
    })
    .into_tool()
}

pub struct ReadFile {
    root: PathBuf,
}

impl ReadFile {
    pub(crate) fn into_tool(self) -> crate::tools::Tool {
        let schema = {
            ToolSchema {
            name: NAME.to_string(),
            description: "Read a UTF-8 text file. Relative paths resolve from the workspace; absolute paths and parent-directory traversal are allowed because this tool is read-only. Output is bounded by default; use offset/max_chars or start_line/end_line for large files, or tail_lines to read the end of a file.".to_string(),
            parameters: json!({
                "file_id": "string optional -- current-session owned file identity; exclusive with path",
                "path": "string optional -- file path; relative paths resolve from the workspace, absolute paths are allowed",
                "offset": "integer optional -- character offset to start reading",
                "max_chars": "integer optional -- max characters to return, default 12000, max 64000",
                "start_line": "integer optional -- 1-based start line",
                "end_line": "integer optional -- inclusive 1-based end line",
                "tail_lines": "integer optional -- return only the last N lines counted from EOF; takes precedence over offset/start_line/end_line"
            }),
            strict: None,
        }
        };
        let mut metadata = crate::tools::ToolMetadata::new(schema, "base");
        metadata.aliases = &[];
        metadata.policy.parallel_safe = true;
        metadata.policy.side_effect = SideEffect::Read;
        metadata.policy.idempotent = true;
        metadata.emoji = "📖";
        crate::tools::Tool::client(metadata, self)
    }
}

#[async_trait]
impl crate::tools::ToolExecutor for ReadFile {
    async fn execute(&self, mut args: Value, ctx: &Invocation) -> Result<ToolOutput, ToolError> {
        if let Some(id) = args.get("file_id").and_then(Value::as_str) {
            if args.get("path").is_some() {
                return Err(ToolError::other("provide file_id or path, not both"));
            }
            let session = ctx.scope.session()?;
            let path = crate::storage::conversation::resources::path_on(
                &mut *session
                    .read_pool()
                    .acquire()
                    .await
                    .map_err(anyhow::Error::from)?,
                id,
            )
            .await?;
            args["path"] = json!(path);
        }
        Ok(ToolOutput::Json(
            read_file_impl(self.root.clone(), args).await?,
        ))
    }
}

async fn read_file_impl(root: PathBuf, args: Value) -> anyhow::Result<Value> {
    let rel = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("path is required"))?;
    let path = crate::tools::core::resolve_read_path(&root, rel);
    if !tokio::fs::try_exists(&path).await? {
        return Ok(json!({"error": format!("File not found: {rel}")}));
    }
    let content = tokio::fs::read_to_string(&path).await?;
    let max_chars = args
        .get("max_chars")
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
