use crate::utils::AsPosixPath;
use serde_json::{json, Value};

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
