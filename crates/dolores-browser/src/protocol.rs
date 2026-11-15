use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_MESSAGE_BYTES: usize = 24 * 1024 * 1024;
pub const MAX_SNAPSHOT_NODES: usize = 10_000;
pub const NATIVE_HOST_NAME: &str = "com.dolores.browser_mcp";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Browser {
    Chrome,
    Edge,
    Firefox,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Dom,
    Tabs,
    Windows,
    Frames,
    Screenshot,
    Cookies,
    Storage,
    Downloads,
    Upload,
    Debugger,
    Evaluate,
    Network,
    NetworkIntercept,
    Console,
    Emulation,
    Dialog,
    Pdf,
    TrustedInput,
    Accessibility,
    Bidi,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Hello {
    pub protocol: u32,
    pub instance_id: String,
    pub browser: Browser,
    pub extension_id: String,
    pub version: String,
    pub capabilities: BTreeSet<Capability>,
}

impl Hello {
    pub fn validate(&self) -> Result<(), BrowserError> {
        if self.protocol != PROTOCOL_VERSION {
            return Err(BrowserError::new(
                "protocol_mismatch",
                "Browser bridge protocol versions differ",
            ));
        }
        if self.instance_id.is_empty()
            || self.instance_id.len() > 128
            || self.extension_id.is_empty()
            || self.extension_id.len() > 256
            || self.version.is_empty()
        {
            return Err(BrowserError::invalid("Invalid browser identity"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Target {
    pub tab_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Invocation {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
    pub operation: Operation,
    pub timeout_ms: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<UploadFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UploadFile {
    pub name: String,
    pub data: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, thiserror::Error)]
#[error("{code}: {message}")]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BrowserError {
    pub code: String,
    pub message: String,
}

impl BrowserError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_params", message)
    }
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new("unsupported", message)
    }
    pub fn unknown() -> Self {
        Self::new(
            "outcome_unknown",
            "The connection or request ended after dispatch; inspect browser state before repeating this action",
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ClientMessage {
    Hello {
        hello: Hello,
    },
    Accepted {
        id: String,
    },
    Result {
        id: String,
        #[serde(default)]
        value: Value,
        #[serde(default)]
        error: Option<BrowserError>,
    },
    Changed {
        revision: u64,
        entity: String,
        #[serde(default)]
        tab_id: Option<String>,
    },
    Ping,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum HostMessage {
    Welcome {
        connection_id: String,
        protocol: u32,
    },
    Execute {
        invocation: Invocation,
    },
    Cancel {
        id: String,
    },
    Pong,
}

/// The same tagged union validates MCP calls, bridge requests and WASM dispatch.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "action",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Operation {
    Tabs {},
    NewTab {
        url: String,
        #[serde(default)]
        active: bool,
    },
    CloseTab {},
    ActivateTab {},
    Navigate {
        url: String,
    },
    Back {},
    Forward {},
    Reload {},
    Frames {},
    Snapshot {
        #[serde(default)]
        interactive: bool,
        #[serde(default = "default_nodes")]
        max_nodes: usize,
        #[serde(default = "default_depth")]
        max_depth: usize,
        #[serde(default)]
        scope: Option<String>,
        #[serde(default)]
        format: SnapshotFormat,
        #[serde(default = "default_chars")]
        max_chars: usize,
        #[serde(default)]
        cursor: Option<String>,
        #[serde(default = "yes")]
        compact: bool,
        #[serde(default)]
        since: Option<String>,
    },
    Query {
        query: PageQuery,
        #[serde(default)]
        scope: Option<String>,
        #[serde(default = "default_results")]
        limit: usize,
        #[serde(default = "default_chars")]
        max_chars: usize,
        #[serde(default)]
        cursor: Option<String>,
    },
    Read {
        #[serde(default = "default_root")]
        locator: String,
        #[serde(default)]
        format: ReadFormat,
        #[serde(default = "default_results")]
        limit: usize,
        #[serde(default = "default_chars")]
        max_chars: usize,
        #[serde(default)]
        cursor: Option<String>,
    },
    Click {
        locator: String,
        #[serde(default)]
        button: MouseButton,
        #[serde(default = "one")]
        count: u8,
    },
    Fill {
        locator: String,
        text: String,
    },
    Type {
        locator: String,
        text: String,
    },
    Press {
        key: String,
        #[serde(default)]
        locator: Option<String>,
    },
    Check {
        locator: String,
        checked: bool,
    },
    Select {
        locator: String,
        values: Vec<String>,
    },
    Hover {
        locator: String,
    },
    Focus {
        locator: String,
    },
    Scroll {
        x: f64,
        y: f64,
        #[serde(default)]
        locator: Option<String>,
    },
    Drag {
        source: String,
        destination: String,
    },
    Wait {
        #[serde(default)]
        locator: Option<String>,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        state: WaitState,
        /// Optional wait-specific budget; overrides the request timeout.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_ms: Option<u64>,
    },
    Evaluate {
        expression: String,
    },
    Screenshot {
        #[serde(default)]
        full_page: bool,
    },
    Pdf {
        #[serde(default)]
        landscape: bool,
    },
    Cookies {
        mode: CookieMode,
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        cookie: Option<Value>,
    },
    Storage {
        mode: StorageMode,
        #[serde(default)]
        area: StorageArea,
        #[serde(default)]
        key: Option<String>,
        #[serde(default)]
        value: Option<String>,
    },
    Downloads {
        #[serde(default)]
        id: Option<i64>,
        #[serde(default)]
        cancel: bool,
    },
    Upload {
        locator: String,
        files: Vec<String>,
    },
    Network {
        #[serde(default)]
        mode: LogMode,
        #[serde(default = "default_entries")]
        limit: usize,
    },
    Console {
        #[serde(default)]
        mode: LogMode,
        #[serde(default = "default_entries")]
        limit: usize,
    },
    Intercept {
        patterns: Vec<String>,
    },
    Respond {
        request_id: String,
        decision: NetworkDecision,
        #[serde(default)]
        response: Option<Value>,
    },
    Emulate {
        #[serde(default)]
        width: Option<u32>,
        #[serde(default)]
        height: Option<u32>,
        #[serde(default)]
        user_agent: Option<String>,
        #[serde(default)]
        offline: Option<bool>,
        #[serde(default)]
        timezone: Option<String>,
        #[serde(default)]
        geolocation: Option<Value>,
    },
    Dialog {
        accept: bool,
        #[serde(default)]
        text: Option<String>,
    },
    Windows {
        mode: WindowMode,
        #[serde(default)]
        window_id: Option<i64>,
        #[serde(default)]
        properties: Option<Value>,
    },
    Cdp {
        method: String,
        #[serde(default)]
        params: Value,
    },
    Bidi {
        method: String,
        #[serde(default)]
        params: Value,
    },
}

fn default_nodes() -> usize {
    200
}
fn default_chars() -> usize {
    12_000
}
fn default_results() -> usize {
    50
}
fn default_root() -> String {
    "body".into()
}
fn yes() -> bool {
    true
}
fn default_depth() -> usize {
    20
}
fn default_entries() -> usize {
    100
}
fn one() -> u8 {
    1
}

macro_rules! values {
    ($name:ident, $first:ident $(, $rest:ident)*) => {
        #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { #[default] $first, $($rest),* }
    }
}
values!(
    ReadFormat, Text, Markdown, Article, Table, Links, Form, Html, Value, Attributes
);
values!(SnapshotFormat, Text, Json);
values!(TextMatch, Contains, Exact, Regex);

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "by",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PageQuery {
    Text {
        text: String,
        #[serde(default)]
        mode: TextMatch,
        #[serde(default)]
        case_sensitive: bool,
    },
    Role {
        role: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        exact: bool,
    },
    Css {
        selector: String,
    },
}
values!(MouseButton, Left, Middle, Right);
values!(WaitState, Visible, Hidden, Attached, Detached);
values!(CookieMode, Get, Set, Remove);
values!(StorageMode, List, Get, Set, Remove, Clear);
values!(StorageArea, Local, Session);
values!(LogMode, List, Start, Stop, Clear);
values!(NetworkDecision, Continue, Abort, Fulfill);
values!(WindowMode, List, Create, Update, Remove);

impl Operation {
    pub fn timeout_override_ms(&self) -> Option<u64> {
        match self {
            Self::Wait { timeout_ms, .. } => *timeout_ms,
            _ => None,
        }
    }
    pub fn action(&self) -> String {
        serde_json::to_value(self).expect("operation serializes")["action"]
            .as_str()
            .unwrap()
            .to_owned()
    }
    pub fn needs_target(&self) -> bool {
        !matches!(
            self,
            Self::Tabs {}
                | Self::NewTab { .. }
                | Self::Windows { .. }
                | Self::Downloads { .. }
                | Self::Cookies { .. }
        )
    }
    pub fn read_only(&self) -> bool {
        matches!(
            self,
            Self::Tabs {}
                | Self::Frames {}
                | Self::Snapshot { .. }
                | Self::Query { .. }
                | Self::Read { .. }
                | Self::Wait { .. }
                | Self::Screenshot { .. }
                | Self::Pdf { .. }
                | Self::Cookies {
                    mode: CookieMode::Get,
                    ..
                }
                | Self::Storage {
                    mode: StorageMode::List | StorageMode::Get,
                    ..
                }
                | Self::Downloads { cancel: false, .. }
                | Self::Network {
                    mode: LogMode::List,
                    ..
                }
                | Self::Console {
                    mode: LogMode::List,
                    ..
                }
                | Self::Windows {
                    mode: WindowMode::List,
                    ..
                }
        )
    }
    pub fn capability(&self) -> Capability {
        match self {
            Self::Tabs {}
            | Self::NewTab { .. }
            | Self::CloseTab {}
            | Self::ActivateTab {}
            | Self::Navigate { .. }
            | Self::Back {}
            | Self::Forward {}
            | Self::Reload {} => Capability::Tabs,
            Self::Frames {} => Capability::Frames,
            Self::Screenshot { .. } => Capability::Screenshot,
            Self::Pdf { .. } => Capability::Pdf,
            Self::Cookies { .. } => Capability::Cookies,
            Self::Storage { .. } => Capability::Storage,
            Self::Downloads { .. } => Capability::Downloads,
            Self::Upload { .. } => Capability::Upload,
            Self::Network { .. } => Capability::Network,
            Self::Console { .. } => Capability::Console,
            Self::Intercept { .. } | Self::Respond { .. } => Capability::NetworkIntercept,
            Self::Emulate { .. } => Capability::Emulation,
            Self::Dialog { .. } => Capability::Dialog,
            Self::Windows { .. } => Capability::Windows,
            Self::Cdp { .. } => Capability::Debugger,
            Self::Evaluate { .. } => Capability::Evaluate,
            Self::Bidi { .. } => Capability::Bidi,
            _ => Capability::Dom,
        }
    }
    pub fn validate(&self) -> Result<(), BrowserError> {
        let locators = match self {
            Self::Snapshot { scope, .. } | Self::Query { scope, .. } => {
                scope.iter().map(String::as_str).collect::<Vec<_>>()
            }
            Self::Read { locator, .. }
            | Self::Click { locator, .. }
            | Self::Fill { locator, .. }
            | Self::Type { locator, .. }
            | Self::Check { locator, .. }
            | Self::Select { locator, .. }
            | Self::Hover { locator }
            | Self::Focus { locator }
            | Self::Upload { locator, .. } => vec![locator.as_str()],
            Self::Press { locator, .. }
            | Self::Scroll { locator, .. }
            | Self::Wait { locator, .. } => locator.iter().map(String::as_str).collect(),
            Self::Drag {
                source,
                destination,
            } => vec![source.as_str(), destination.as_str()],
            _ => vec![],
        };
        for locator in locators {
            crate::locator::parse(locator)?;
        }
        if let Some(timeout) = self.timeout_override_ms()
            && !(100..=120_000).contains(&timeout)
        {
            return Err(BrowserError::invalid("wait.timeoutMs must be 100..120000"));
        }
        if let Self::Wait { locator, text, .. } = self {
            if locator.is_none() && text.is_none() {
                return Err(BrowserError::invalid("wait requires locator or text"));
            }
            if text
                .as_ref()
                .is_some_and(|s| s.trim().is_empty() || s.chars().count() > 2000)
            {
                return Err(BrowserError::invalid(
                    "wait.text requires 1..2000 characters",
                ));
            }
        }
        match self {
            Self::Snapshot { max_chars, .. }
            | Self::Query { max_chars, .. }
            | Self::Read { max_chars, .. }
                if !(1024..=100_000).contains(max_chars) =>
            {
                return Err(BrowserError::invalid("maxChars must be 1024..100000"));
            }
            Self::Query { limit, .. } | Self::Read { limit, .. } if !(1..=1000).contains(limit) => {
                return Err(BrowserError::invalid("limit must be 1..1000"));
            }
            _ => {}
        }
        if let Self::Query { query, .. } = self {
            query.validate()?;
        }
        match self {
            Self::Navigate { url } | Self::NewTab { url, .. }
                if !(url.starts_with("https://")
                    || url.starts_with("http://")
                    || url == "about:blank"
                    || url.starts_with("file://")) =>
            {
                return Err(BrowserError::invalid(
                    "Navigation requires an HTTP(S), file URL or about:blank",
                ));
            }
            Self::Snapshot {
                max_nodes,
                max_depth,
                ..
            } if *max_nodes == 0
                || *max_nodes > MAX_SNAPSHOT_NODES
                || *max_depth == 0
                || *max_depth > 100 =>
            {
                return Err(BrowserError::invalid(
                    "Snapshot bounds: 1..10000 nodes, 1..100 depth",
                ));
            }
            Self::Click { count, .. } if !(1..=3).contains(count) => {
                return Err(BrowserError::invalid("Click count must be 1..3"));
            }
            Self::Network { limit, .. } | Self::Console { limit, .. }
                if *limit == 0 || *limit > 1000 =>
            {
                return Err(BrowserError::invalid("Log limit must be 1..1000"));
            }
            Self::Upload { files, .. } if files.is_empty() || files.len() > 100 => {
                return Err(BrowserError::invalid("Upload requires 1..100 files"));
            }
            Self::Select { values, .. } if values.is_empty() => {
                return Err(BrowserError::invalid("Select requires at least one value"));
            }
            _ => {}
        }
        Ok(())
    }
    pub fn observation(&self) -> bool {
        matches!(
            self,
            Self::Snapshot { .. } | Self::Query { .. } | Self::Read { .. }
        )
    }
}

impl PageQuery {
    pub fn validate(&self) -> Result<(), BrowserError> {
        let pattern = match self {
            Self::Text { text, .. } => text,
            Self::Role { role, .. } => role,
            Self::Css { selector } => selector,
        };
        if pattern.is_empty() || pattern.chars().count() > 2000 {
            return Err(BrowserError::invalid(
                "Query must contain 1..2000 characters",
            ));
        }
        if let Self::Text {
            text,
            mode: TextMatch::Regex,
            case_sensitive,
        } = self
        {
            regex::RegexBuilder::new(text)
                .case_insensitive(!case_sensitive)
                .size_limit(1_000_000)
                .build()
                .map_err(|e| BrowserError::invalid(format!("Invalid query regex: {e}")))?;
        }
        Ok(())
    }
}
