use dolores_browser::{BrowserError, Operation};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const SUPPORTED_ACTIONS: &[&str] = &[
    "tabs",
    "new_tab",
    "close_tab",
    "activate_tab",
    "navigate",
    "back",
    "forward",
    "reload",
    "snapshot",
    "query",
    "read",
    "screenshot",
    "click",
    "fill",
    "type",
    "press",
    "check",
    "select",
    "hover",
    "focus",
    "scroll",
    "drag",
    "wait",
    "evaluate",
    "storage",
];
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserRequest {
    #[serde(default)]
    pub tab_id: Option<String>,
    pub operation: Operation,
    #[serde(default = "default_timeout")]
    pub timeout_ms: u64,
    /// Optional local PNG destination for screenshot only. Relative to the
    /// caller's workspace; absolute paths are also accepted. Creates parent
    /// directories and replaces an existing file. Image content is still returned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}
fn default_timeout() -> u64 {
    30_000
}
impl BrowserRequest {
    pub fn effective_timeout_ms(&self) -> u64 {
        self.operation
            .timeout_override_ms()
            .unwrap_or(self.timeout_ms)
    }
    pub fn validate(&self) -> Result<(), BrowserError> {
        self.operation.validate()?;
        if let Some(path) = &self.path {
            if !matches!(self.operation, Operation::Screenshot { .. }) {
                return Err(BrowserError::invalid(
                    "path is only supported for screenshot",
                ));
            }
            if path.trim().is_empty() || path.contains('\0') {
                return Err(BrowserError::invalid(
                    "path must be a nonempty local file path",
                ));
            }
        }
        if !SUPPORTED_ACTIONS.contains(&self.operation.action().as_str()) {
            return Err(BrowserError::unsupported(
                "This action requires an external browser driver",
            ));
        }
        if matches!(self.operation, Operation::Screenshot { full_page: true }) {
            return Err(BrowserError::unsupported(
                "The built-in browser captures the current viewport; fullPage is not supported",
            ));
        }
        if !(100..=120_000).contains(&self.timeout_ms) {
            return Err(BrowserError::invalid("timeoutMs must be 100..120000"));
        }
        if self
            .tab_id
            .as_ref()
            .is_some_and(|id| id.trim().is_empty() || id.len() > 128)
        {
            return Err(BrowserError::invalid(
                "tabId must be a nonempty ID from tabs or new_tab; omit it to use the active tab",
            ));
        }
        if let Operation::NewTab { url, .. } | Operation::Navigate { url } = &self.operation {
            let url =
                url::Url::parse(url).map_err(|error| BrowserError::invalid(error.to_string()))?;
            if !matches!(url.scheme(), "http" | "https") && url.as_str() != "about:blank" {
                return Err(BrowserError::invalid(
                    "Built-in browser navigation requires HTTP(S) or about:blank",
                ));
            }
        }
        Ok(())
    }
}
pub fn schema() -> Value {
    let mut schema =
        serde_json::to_value(schemars::schema_for!(BrowserRequest)).expect("browser schema");
    let operation = &mut schema["$defs"]["Operation"];
    let variants = operation
        .get_mut("oneOf")
        .expect("tagged browser operation union")
        .as_array_mut()
        .unwrap();
    variants.retain(|variant| {
        SUPPORTED_ACTIONS.contains(&variant["properties"]["action"]["const"].as_str().unwrap())
    });
    for variant in variants {
        for field in ["locator", "scope", "source", "destination"] {
            if let Some(property) = variant["properties"].get_mut(field) {
                property["description"] = dolores_browser::LOCATOR_DESCRIPTION.into();
            }
        }
        if variant["properties"]["action"]["const"] == "screenshot" {
            variant["properties"]["fullPage"]["const"] = false.into();
        }
        if variant["properties"]["action"]["const"] == "wait" {
            variant["properties"]["timeoutMs"]["minimum"] = 100.into();
            variant["properties"]["timeoutMs"]["maximum"] = 120_000.into();
        }
    }
    schema["properties"]["timeoutMs"]["minimum"] = 100.into();
    schema["properties"]["timeoutMs"]["maximum"] = 120_000.into();
    schema["properties"]["timeoutMs"]["description"] =
        "Request timeout, 100..120000 ms; wait.timeoutMs overrides this value for waits.".into();
    schema["properties"]["tabId"]["description"] = "Optional explicit tab ID. When omitted, page actions use the tab active at dispatch. Invalid explicit IDs fail without falling back. Use tabs/new_tab/activate_tab/close_tab to manage pages.".into();
    schema
}
