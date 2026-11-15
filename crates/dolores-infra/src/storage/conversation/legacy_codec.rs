//! Explicit migration of historical SDK encodings. Never used by new log reads.
use rig_core::message::AssistantContent;
use serde_json::{Value, json};
pub(super) fn migrate_message_value(message: &mut Value) {
    let Some(message) = message.as_object_mut() else {
        return;
    };
    let role = message
        .get("role")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let Some(content) = message.get_mut("content") else {
        return;
    };
    match role.as_deref() {
        Some("assistant") => {
            migrate_rig_041_assistant_content(content);
            migrate_rig_045_content(content, true);
        }
        Some("user") => migrate_rig_041_user_content_value(content),
        _ => {}
    }
    message.remove("id");
}

fn migrate_rig_041_assistant_content(content: &mut Value) {
    let Some(content) = content.as_array_mut() else {
        return;
    };
    for item in content {
        let Some(item) = item.as_object_mut() else {
            continue;
        };
        let current_type = item.get("type").and_then(Value::as_str);
        let is_current = matches!(
            current_type,
            Some("text" | "toolcall" | "reasoning" | "image")
        );
        if is_current {
            continue;
        }

        let legacy_type = if item.contains_key("function") {
            "toolcall"
        } else if item.contains_key("text") {
            "text"
        } else if item.contains_key("data") {
            "image"
        } else if item.contains_key("content") {
            "reasoning"
        } else {
            continue;
        };
        item.insert("type".to_string(), Value::String(legacy_type.to_string()));
        match legacy_type {
            "toolcall" => migrate_rig_041_tool_identity(item, "id", false),
            "text" => move_flattened_additional_params(item, &["type", "text"]),
            "image" => {
                move_flattened_additional_params(item, &["type", "data", "media_type", "detail"])
            }
            "reasoning" => {}
            _ => unreachable!(),
        }
    }
}

pub(crate) fn migrate_rig_041_user_content_value(content: &mut Value) {
    let Some(content) = content.as_array_mut() else {
        return;
    };
    for item in content.iter_mut() {
        let Some(item) = item.as_object_mut() else {
            continue;
        };
        if item.get("type").and_then(Value::as_str) != Some("toolresult")
            || item.contains_key("call")
            || !item.contains_key("id")
        {
            continue;
        }
        migrate_rig_041_tool_identity(item, "call", true);
        let Some(result_content) = item.get_mut("content").and_then(Value::as_array_mut) else {
            continue;
        };
        for result_item in result_content {
            let Some(result_item) = result_item.as_object_mut() else {
                continue;
            };
            match result_item.get("type").and_then(Value::as_str) {
                Some("text") => move_flattened_additional_params(result_item, &["type", "text"]),
                Some("image") => move_flattened_additional_params(
                    result_item,
                    &["type", "data", "media_type", "detail"],
                ),
                _ => {}
            }
        }
    }
    for item in content {
        migrate_rig_045_item(item, false);
    }
}

/// Read-only adapter for persisted pre-0.45 records. Stored bytes stay immutable.
fn migrate_rig_045_content(content: &mut Value, assistant: bool) {
    if let Some(content) = content.as_array_mut() {
        for item in content {
            migrate_rig_045_item(item, assistant);
        }
    }
}
fn migrate_rig_045_item(item: &mut Value, assistant: bool) {
    let original = item.clone();
    let kind = item
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let Some(object) = item.as_object_mut() else {
        return;
    };
    if kind == "toolcall" || kind == "toolresult" {
        let field = if kind == "toolcall" { "id" } else { "call" };
        if let Some(id) = object.get(field).and_then(Value::as_str).map(str::to_owned) {
            object.insert(
                field.into(),
                json!({"provider": if id.is_empty() { "legacy_missing_id" } else { &id }}),
            );
        }
        if kind == "toolresult" {
            object.entry("is_error").or_insert(json!(false));
            if object
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .is_empty()
            {
                object.insert("name".into(), json!("legacy_unknown_tool"));
            }
            if let Some(content) = object.get_mut("content") {
                migrate_rig_045_content(content, false);
            }
        }
    }
    if kind == "reasoning" && !object.contains_key("text") {
        let text = object
            .get("content")
            .and_then(Value::as_array)
            .map(|parts| {
                parts
                    .iter()
                    .filter_map(|part| part.get("text").or_else(|| part.get("summary")))
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        object.insert("text".into(), json!(text));
        object.entry("redacted").or_insert(json!(false));
    }
    if assistant
        && !object.contains_key("native")
        && (object.contains_key("provider")
            || object.contains_key("additional_params")
            || kind == "reasoning" && original.get("content").is_some())
    {
        if let Ok(block) = serde_json::from_value::<AssistantContent>(item.clone()) {
            let mut native = original;
            if kind == "toolcall"
                && let Some(id) = native.pointer("/provider/item_id").cloned()
            {
                native["id"] = id;
            }
            if let Some(extra) = native
                .get("additional_params")
                .and_then(Value::as_object)
                .cloned()
            {
                native.as_object_mut().unwrap().extend(extra);
            }
            *item = serde_json::to_value(block.with_native(native))
                .expect("assistant block is serializable");
        }
    }
}

fn migrate_rig_041_tool_identity(
    item: &mut serde_json::Map<String, Value>,
    id_field: &str,
    needs_name: bool,
) {
    let old_id = item
        .remove("id")
        .and_then(|value| value.as_str().map(str::to_owned));
    let call_id = item
        .remove("call_id")
        .and_then(|value| value.as_str().map(str::to_owned))
        .filter(|value| !value.is_empty());
    let Some(old_id) = old_id.filter(|value| !value.is_empty()) else {
        return;
    };
    let correlation_id = call_id.clone().unwrap_or_else(|| old_id.clone());
    let has_distinct_item_id = call_id.is_some() && old_id != correlation_id;
    item.insert(id_field.to_string(), Value::String(correlation_id.clone()));

    let mut provider = serde_json::Map::new();
    provider.insert("call_id".to_string(), Value::String(correlation_id));
    if has_distinct_item_id {
        provider.insert("item_id".to_string(), Value::String(old_id));
    }
    item.insert("provider".to_string(), Value::Object(provider));
    if needs_name {
        item.entry("name".to_string())
            .or_insert_with(|| Value::String(String::new()));
    }
}

fn move_flattened_additional_params(
    item: &mut serde_json::Map<String, Value>,
    known_fields: &[&str],
) {
    let extra_keys = item
        .keys()
        .filter(|key| !known_fields.contains(&key.as_str()) && key.as_str() != "additional_params")
        .cloned()
        .collect::<Vec<_>>();
    if extra_keys.is_empty() {
        return;
    }
    let mut additional_params = serde_json::Map::new();
    for key in extra_keys {
        if let Some(value) = item.remove(&key) {
            additional_params.insert(key, value);
        }
    }
    item.insert(
        "additional_params".to_string(),
        Value::Object(additional_params),
    );
}
