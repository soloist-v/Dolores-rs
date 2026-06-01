use serde_json::Value;
use std::collections::HashSet;

pub(super) fn extract_frontmatter(content: &str) -> Option<&str> {
    let rest = content
        .strip_prefix("---\n")
        .or_else(|| content.strip_prefix("---\r\n"))?;
    let end = rest.find("\n---").or_else(|| rest.find("\r\n---"))?;
    Some(&rest[..end])
}

pub(super) fn fts_query(query: &str) -> Option<String> {
    let terms = search_terms(query);
    if terms.is_empty() {
        return None;
    }
    Some(
        terms
            .into_iter()
            .map(|term| format!("{term}*"))
            .collect::<Vec<_>>()
            .join(" OR "),
    )
}

pub(super) fn should_skip_dir(name: &str) -> bool {
    matches!(
        name,
        ".git"
            | ".github"
            | ".archive"
            | ".venv"
            | "venv"
            | "node_modules"
            | "target"
            | "__pycache__"
            | ".pytest_cache"
    )
}

pub(super) fn split_list_text(text: &str) -> Vec<String> {
    text.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .flat_map(|part| part.split_whitespace())
        .map(|part| part.trim_matches(['"', '\'']))
        .map(normalize_meta_text)
        .filter(|part| !part.is_empty())
        .collect()
}

pub(super) fn merge_lists(a: Vec<String>, b: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    a.into_iter()
        .chain(b)
        .map(|item| normalize_meta_text(&item))
        .filter(|item| !item.is_empty() && seen.insert(item.clone()))
        .collect()
}

pub(super) fn normalize_meta_text(text: &str) -> String {
    text.trim().trim_matches(['"', '\'']).to_string()
}

pub(super) fn parse_json_array(text: String) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(&text).unwrap_or_default()
}

pub(super) fn empty_string_to_null(text: String) -> Value {
    if text.trim().is_empty() {
        Value::Null
    } else {
        Value::String(text)
    }
}

pub(super) fn fnv1a64(bytes: &[u8]) -> String {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("fnv1a64:{hash:016x}")
}

fn search_terms(text: &str) -> Vec<String> {
    let mut terms = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            current.push(ch.to_ascii_lowercase());
        } else if !current.is_empty() {
            terms.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        terms.push(current);
    }
    terms.sort();
    terms.dedup();
    terms
}
