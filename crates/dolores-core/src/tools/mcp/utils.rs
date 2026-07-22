use rmcp::model::JsonObject;
use serde_json::{Map, Value};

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
