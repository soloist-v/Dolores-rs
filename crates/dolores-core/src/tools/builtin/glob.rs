use super::utils::{parse_workspace_slice, select_workspace_values};
use crate::tools::ToolSpec;
use crate::utils::AsPosixPath;
use anyhow::anyhow;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
pub(crate) const NAME: &'static str = "glob";
pub(crate) fn make(root: impl AsRef<Path>) -> ToolSpec {
    let root = root.as_ref();
    let root = root.to_path_buf();
    let root = root.clone();
    let mut tool = ToolSpec::new(
        NAME,
        "Recursively find file system paths by glob pattern. Relative patterns resolve from the workspace; absolute patterns and parent-directory traversal are allowed because this tool is read-only. For direct children of a known workspace directory, prefer list_files with name regex filters.",
        json!({
            "pattern": "string -- glob pattern; relative patterns resolve from the workspace, absolute patterns are allowed",
            "slice": "array optional -- [start, stop, step] over sorted matches; null/[]/[start]/[start, stop] are normalized; stop may be null; max returned entries is clamped internally"
        }),
        move |args: Value| glob_impl(root.clone(), args),
    );
    tool.is_readonly = true;
    tool
}

async fn glob_impl(root: PathBuf, args: Value) -> anyhow::Result<Value> {
    let pattern = args
        .get("pattern")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("pattern is required"))?;
    let requested_slice = parse_workspace_slice(args.get("slice"), "glob")?;
    let root_for_glob = tokio::fs::canonicalize(&root)
        .await
        .unwrap_or_else(|_| root.clone());
    let full_pattern = root_for_glob.join(pattern).to_string_lossy().to_string();
    let mut files = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<Value>> {
        let mut files = Vec::new();
        for item in glob::glob(&full_pattern)?.flatten() {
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
