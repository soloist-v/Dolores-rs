use anyhow::{Context, anyhow, bail};
use http::{HeaderName, HeaderValue};
use rmcp::model::JsonObject;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::env;
use std::path::{Path, PathBuf};

pub(super) fn env_object(value: &Value) -> anyhow::Result<Vec<(String, String)>> {
    let Value::Object(map) = value else {
        bail!("MCP server env must be an object");
    };
    map.iter()
        .map(|(key, value)| {
            let value = value
                .as_str()
                .ok_or_else(|| anyhow!("MCP server env value for {key} must be a string"))?;
            Ok((key.clone(), value.to_string()))
        })
        .collect()
}

pub(super) fn header_object(value: &Value) -> anyhow::Result<HashMap<HeaderName, HeaderValue>> {
    let Value::Object(map) = value else {
        bail!("MCP server headers must be an object");
    };
    let mut headers = HashMap::new();
    for (key, value) in map {
        let header_name = key
            .parse::<HeaderName>()
            .with_context(|| format!("invalid MCP server header name {key}"))?;
        let header_value = value
            .as_str()
            .ok_or_else(|| anyhow!("MCP server header value for {key} must be a string"))?
            .parse::<HeaderValue>()
            .with_context(|| format!("invalid MCP server header value for {key}"))?;
        headers.insert(header_name, header_value);
    }
    Ok(headers)
}

pub(super) fn normalized_bearer_token(value: Option<&str>) -> Option<String> {
    let value = value?.trim();
    if value.is_empty() {
        return None;
    }
    Some(
        value
            .strip_prefix("Bearer ")
            .or_else(|| value.strip_prefix("bearer "))
            .unwrap_or(value)
            .trim()
            .to_string(),
    )
}

pub(super) fn map_to_json_object(map: Map<String, Value>) -> JsonObject {
    map.into_iter().collect()
}

pub(super) fn resolve_stdio_command(command: &str) -> PathBuf {
    let path = PathBuf::from(command);
    if path.is_absolute() || has_path_separator(command) {
        return path;
    }
    find_command_on_path(command).unwrap_or(path)
}

fn find_command_on_path(command: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    let extensions = command_extensions(command);
    for dir in env::split_paths(&path) {
        for extension in &extensions {
            let candidate = dir.join(format!("{command}{extension}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(windows)]
fn command_extensions(command: &str) -> Vec<String> {
    if Path::new(command).extension().is_some() {
        return vec![String::new()];
    }
    env::var_os("PATHEXT")
        .map(|value| {
            env::split_paths(&value)
                .map(|path| path.to_string_lossy().to_string())
                .filter(|value| !value.trim().is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|values| !values.is_empty())
        .unwrap_or_else(|| {
            [".COM", ".EXE", ".BAT", ".CMD"]
                .into_iter()
                .map(str::to_string)
                .collect()
        })
}

#[cfg(not(windows))]
fn command_extensions(_command: &str) -> Vec<String> {
    vec![String::new()]
}

fn has_path_separator(value: &str) -> bool {
    value.contains('/') || value.contains('\\')
}
