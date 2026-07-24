use crate::tools::core::error::ToolError;
use crate::utils::text::stable_text_hash;
use regex::Regex;
use serde_json::{Value, json};

pub const MAX_WORKSPACE_LIST_RETURNED: usize = 200;
pub const EXPECTED_HASH_MISSING: &str = ".missing";

#[derive(Clone, Copy)]
pub(super) struct WorkspaceSlice {
    pub(super) start: usize,
    pub(super) stop: Option<usize>,
    pub(super) step: usize,
}

pub(super) struct WorkspaceValueSelection {
    pub(super) entries: Vec<Value>,
    pub(super) start: usize,
    pub(super) stop: usize,
    pub(super) step: usize,
    pub(super) returned_count: usize,
    pub(super) has_more: bool,
    pub(super) next_slice: Option<WorkspaceSlice>,
}

pub(super) fn parse_list_files_regex(
    value: Option<&Value>,
    name: &str,
) -> Result<Option<Regex>, ToolError> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let raw = value
        .as_str()
        .ok_or_else(|| {
            ToolError::other(format!(
                "list_files {name} must be a string, null, or omitted"
            ))
        })?
        .trim();
    if raw.is_empty() {
        return Ok(None);
    }
    Regex::new(raw)
        .map(Some)
        .map_err(|exc| ToolError::other(format!("invalid list_files {name} {raw:?}: {exc}")))
}

pub(super) fn parse_workspace_slice(
    value: Option<&Value>,
    tool_name: &str,
) -> Result<WorkspaceSlice, ToolError> {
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
    let items = value.as_array().ok_or_else(|| {
        ToolError::other(format!("{tool_name} slice must be [start, stop, step]"))
    })?;
    if items.len() > 3 {
        return Err(ToolError::other(format!(
            "{tool_name} slice accepts at most 3 values: [start, stop, step]"
        )));
    }
    let start = parse_workspace_slice_usize(items.first(), "start", tool_name)?.unwrap_or(0);
    let stop = parse_workspace_slice_usize(items.get(1), "stop", tool_name)?;
    let step = parse_workspace_slice_usize(items.get(2), "step", tool_name)?.unwrap_or(1);
    if step == 0 {
        return Err(ToolError::other(format!(
            "{tool_name} slice step must be greater than 0"
        )));
    }
    if let Some(stop) = stop
        && stop < start
    {
        return Err(ToolError::other(format!(
            "{tool_name} slice stop must be greater than or equal to start"
        )));
    }
    Ok(WorkspaceSlice { start, stop, step })
}

pub(super) fn parse_workspace_slice_usize(
    value: Option<&Value>,
    name: &str,
    tool_name: &str,
) -> Result<Option<usize>, ToolError> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let number = value.as_u64().ok_or_else(|| {
        ToolError::other(format!(
            "{tool_name} slice {name} must be a non-negative integer or null"
        ))
    })?;
    Ok(Some(number.min(usize::MAX as u64) as usize))
}

pub(super) fn matches_list_files_regexes(
    include_regex: Option<&Regex>,
    exclude_regex: Option<&Regex>,
    name: &str,
) -> bool {
    include_regex.is_none_or(|regex| regex.is_match(name))
        && exclude_regex.is_none_or(|regex| !regex.is_match(name))
}

pub(super) fn select_workspace_values(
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

pub fn expected_hash_is_missing(expected_hash: Option<&Value>) -> bool {
    expected_hash.and_then(Value::as_str).map(str::trim) == Some(EXPECTED_HASH_MISSING)
}

pub fn check_expected_hash(content: &str, expected_hash: Option<&Value>) -> Option<Value> {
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

pub(super) fn required_string_arg<'a>(args: &'a Value, name: &str) -> Result<&'a str, ToolError> {
    args.get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::Other(format!("{name} is required and must be a string")))
}

pub(super) fn optional_bool_arg(
    args: &Value,
    name: &str,
    default: bool,
) -> Result<bool, ToolError> {
    match args.get(name) {
        None => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(ToolError::other(format!("{name} must be a boolean"))),
    }
}

pub(super) fn validate_optional_string_arg(args: &Value, name: &str) -> Result<(), ToolError> {
    match args.get(name) {
        None | Some(Value::String(_)) => Ok(()),
        Some(_) => Err(ToolError::other(format!("{name} must be a string"))),
    }
}
