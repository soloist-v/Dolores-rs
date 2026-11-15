use crate::{BrowserError, Operation};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub profile: String,
    pub input_schema: Value,
    pub read_only: bool,
}

const DESCRIPTIONS: &[(&str, &str, &str, bool)] = &[
    (
        "tabs",
        "tabs",
        "List tabs, their IDs, titles and URLs. Always use explicit connection and tab IDs.",
        true,
    ),
    (
        "new_tab",
        "tabs",
        "Open a new tab and return its ID. Existing user tabs remain untouched.",
        false,
    ),
    (
        "close_tab",
        "tabs",
        "Close the explicitly specified tab.",
        false,
    ),
    (
        "activate_tab",
        "tabs",
        "Activate the specified tab and focus its window.",
        false,
    ),
    (
        "navigate",
        "core",
        "Navigate a tab. Previous document references become stale; take a fresh snapshot.",
        false,
    ),
    ("back", "core", "Navigate back in tab history.", false),
    ("forward", "core", "Navigate forward in tab history.", false),
    (
        "reload",
        "core",
        "Reload a tab. Take a fresh snapshot before using element references.",
        false,
    ),
    (
        "frames",
        "tabs",
        "List frames and frame IDs. Specify frameId to operate inside an iframe.",
        true,
    ),
    (
        "snapshot",
        "core",
        "Read a compact semantic page overview as text by default. Includes stable refs, heading levels, URLs and control state. Scope to a CSS selector/ref, use compact=false to expand lists/tables, format=json for nodes, nextCursor for continuation, or since=revision for bounded deltas (mode=full replaces the baseline). Source is semantic_dom, not a native accessibility tree.",
        true,
    ),
    (
        "query",
        "core",
        "Find page content by text (contains/exact/regex), role and accessible name, or CSS. Optional scope selects a region by ref/CSS. Returns refs, context, excerpts and bounded pages with nextCursor. A sourceTruncated result is partial, not proof of absence.",
        true,
    ),
    (
        "read",
        "core",
        "Read a region selected by ref/CSS (body by default). Formats: text, markdown, article (main/article content), table (rows/cells/spans), links, form, html, value or attributes. Use nextCursor to continue bounded output; stale_cursor requires a fresh read. Prefer text observations before screenshots.",
        true,
    ),
    (
        "click",
        "core",
        "Click a visible, enabled and unobscured element. Chromium uses trusted input; extension-only Firefox reports DOM input mode.",
        false,
    ),
    (
        "fill",
        "core",
        "Replace a form field's value and dispatch input/change events.",
        false,
    ),
    (
        "type",
        "core",
        "Insert text into the specified editable element.",
        false,
    ),
    (
        "press",
        "core",
        "Press a key or chord, e.g. Enter, Tab or Control+a. Native input depends on connection capabilities.",
        false,
    ),
    (
        "check",
        "core",
        "Set a checkbox or radio to the requested state.",
        false,
    ),
    (
        "select",
        "core",
        "Select option values in a select element.",
        false,
    ),
    ("hover", "core", "Move the pointer over an element.", false),
    ("focus", "core", "Focus an element.", false),
    (
        "scroll",
        "core",
        "Scroll the document or an element by pixel deltas.",
        false,
    ),
    (
        "drag",
        "core",
        "Drag an element to another element. Native versus DOM input mode is reported.",
        false,
    ),
    (
        "wait",
        "core",
        "Wait for an element state or document text. Use timeoutMs to bound waiting; no fixed sleeps.",
        true,
    ),
    (
        "evaluate",
        "debug",
        "Evaluate JavaScript in the target page. Expressions can change page state; never automatically retry after outcome_unknown.",
        false,
    ),
    (
        "screenshot",
        "core",
        "Capture PNG image content. Full-page capture requires an appropriate browser driver.",
        true,
    ),
    (
        "pdf",
        "debug",
        "Print the page to PDF when the driver advertises PDF support.",
        true,
    ),
    (
        "cookies",
        "state",
        "Read, set or remove browser cookies; set/remove require a cookie descriptor.",
        false,
    ),
    (
        "storage",
        "state",
        "Read or modify the target page's localStorage or sessionStorage.",
        false,
    ),
    (
        "downloads",
        "state",
        "List browser downloads, or cancel a specific download.",
        false,
    ),
    (
        "upload",
        "core",
        "Set a file input to existing absolute paths on the browser host.",
        false,
    ),
    (
        "network",
        "network",
        "Start, stop, clear or query a bounded network event buffer. Notification events only invalidate; this call reads data.",
        false,
    ),
    (
        "console",
        "debug",
        "Start, stop, clear or query a bounded console/error buffer.",
        false,
    ),
    (
        "intercept",
        "network",
        "Pause requests matching URL patterns. Empty patterns disable interception; respond to each paused request.",
        false,
    ),
    (
        "respond",
        "network",
        "Continue, abort or fulfill a paused request. response contains protocol-specific override fields.",
        false,
    ),
    (
        "emulate",
        "debug",
        "Set viewport, user agent, offline mode, timezone or geolocation according to driver capabilities.",
        false,
    ),
    (
        "dialog",
        "core",
        "Accept or dismiss the currently open JavaScript dialog, optionally supplying prompt text.",
        false,
    ),
    (
        "windows",
        "tabs",
        "List, create, update or remove a browser window.",
        false,
    ),
    (
        "cdp",
        "debug",
        "Execute a Chrome DevTools Protocol method within the debugger API's permitted domains.",
        false,
    ),
    (
        "bidi",
        "debug",
        "Execute a WebDriver BiDi command on a connected Firefox Remote Agent.",
        false,
    ),
];

pub fn tool_definitions(profiles: &BTreeSet<String>) -> Vec<ToolDefinition> {
    let schema = serde_json::to_value(schemars::schema_for!(Operation)).expect("schema serializes");
    let variants = schema
        .get("oneOf")
        .or_else(|| schema.get("anyOf"))
        .and_then(Value::as_array)
        .expect("tagged operation union");
    let mut tools = Vec::new();
    for variant in variants {
        let action = variant["properties"]["action"]["const"]
            .as_str()
            .expect("operation tag");
        let (_, profile, description, read_only) = DESCRIPTIONS
            .iter()
            .find(|(name, ..)| *name == action)
            .expect("every operation has tool documentation");
        if !profiles.contains("all") && !profiles.contains(*profile) {
            continue;
        }
        let mut input = variant.clone();
        let properties = input["properties"].as_object_mut().unwrap();
        for field in ["locator", "scope", "source", "destination"] {
            if let Some(property) = properties.get_mut(field) {
                property["description"] = crate::LOCATOR_DESCRIPTION.into();
            }
        }
        properties.remove("action");
        properties.insert("connection".into(), json!({"type":"string", "minLength":1,"description":"Connection ID returned by browser_connections."}));
        properties.insert("tabId".into(), json!({"type":"string","description":"Explicit target tab ID. Required for page operations."}));
        properties.insert(
            "frameId".into(),
            json!({"type":"string","description":"Optional frame ID returned by browser_frames."}),
        );
        properties.insert(
            "timeoutMs".into(),
            json!({"type":"integer","minimum":100,"maximum":120000,"default":30000}),
        );
        let required = input["required"].as_array_mut().unwrap();
        required.retain(|name| name != "action");
        required.push(json!("connection"));
        if !matches!(
            action,
            "tabs" | "new_tab" | "windows" | "downloads" | "cookies"
        ) {
            required.push(json!("tabId"));
        }
        if let Some(defs) = schema.get("$defs") {
            input["$defs"] = defs.clone();
        }
        tools.push(ToolDefinition {
            name: format!("browser_{action}"),
            description: (*description).into(),
            profile: (*profile).into(),
            input_schema: input,
            read_only: *read_only,
        });
    }
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    tools
}

pub fn parse_operation(action: &str, mut arguments: Value) -> Result<Operation, BrowserError> {
    let object = arguments
        .as_object_mut()
        .ok_or_else(|| BrowserError::invalid("Arguments must be an object"))?;
    object.insert("action".into(), Value::String(action.to_owned()));
    let operation: Operation = serde_json::from_value(arguments)
        .map_err(|error| BrowserError::invalid(error.to_string()))?;
    operation.validate()?;
    Ok(operation)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_covers_the_protocol_with_closed_typed_schemas() {
        let tools = tool_definitions(&BTreeSet::from(["all".into()]));
        assert_eq!(tools.len(), DESCRIPTIONS.len());
        for tool in tools {
            assert_eq!(tool.input_schema["additionalProperties"], false);
            assert!(tool.input_schema["properties"].get("action").is_none());
            assert!(tool.input_schema["properties"]["connection"].is_object());
        }
    }
    #[test]
    fn rejects_unknown_fields_and_unbounded_queries() {
        assert!(parse_operation("click", json!({"locator":"button", "script":"bad"})).is_err());
        assert!(parse_operation("snapshot", json!({"maxNodes":10001})).is_err());
        assert!(parse_operation("new_tab", json!({"url":"javascript:alert(1)"})).is_err());
        assert!(parse_operation("click", json!({"locator":"@e1"})).is_ok());
        assert_eq!(
            tool_definitions(&BTreeSet::from(["core".into()]))
                .iter()
                .filter(|tool| tool.profile != "core")
                .count(),
            0
        );
    }
}
