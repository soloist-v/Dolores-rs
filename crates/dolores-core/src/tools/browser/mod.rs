mod tool_impl;

use crate::config::ConfigTemplateContext;
use crate::tools::browser::tool_impl::run_browser_action;
use crate::tools::ToolSpec;
use crate::utils::AsPosixPath;
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;

const DEFAULT_MAX_OUTPUT_CHARS: u64 = 20_000;
const MAX_OUTPUT_CHARS: u64 = 50_000;
const DEFAULT_TIMEOUT_MS: u64 = 10_000;
const DEFAULT_OPEN_TIMEOUT_MS: u64 = 10_000;
const MAX_TIMEOUT_MS: u64 = 120_000;
const STDOUT_LIMIT: usize = 24_000;
const STDERR_LIMIT: usize = 8_000;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Deserialize, Default)]
pub struct BrowserToolConfig {
    #[serde(default)]
    pub headed: bool,
    #[serde(default)]
    pub program: Option<String>,
}

impl BrowserToolConfig {
    fn from_value(value: Option<Value>) -> Result<Self> {
        match value {
            Some(value) => serde_json::from_value(value)
                .context("browser builtin config must be an object, for example { headed: true, program: \"agent-browser\" }"),
            None => Ok(Self::default()),
        }
    }
}

#[derive(Clone)]
struct BrowserToolRuntime {
    workspace: PathBuf,
    session_id: String,
    session_dir: PathBuf,
    browser_dir: PathBuf,
    profile_dir: PathBuf,
    screenshots_dir: PathBuf,
    downloads_dir: PathBuf,
    config: BrowserToolConfig,
}

impl BrowserToolRuntime {
    fn new(config: ConfigTemplateContext, tool_config: BrowserToolConfig) -> Self {
        let browser_dir = config.session_dir.join("browser");
        Self {
            workspace: config.workspace,
            session_id: config.session_id,
            session_dir: config.session_dir,
            profile_dir: browser_dir.join("profile"),
            screenshots_dir: browser_dir.join("screenshots"),
            downloads_dir: browser_dir.join("downloads"),
            browser_dir,
            config: tool_config,
        }
    }

    fn session_name(&self) -> String {
        format!("dolores-{}", self.session_id)
    }
}

pub fn create_browser_tool(
    config: ConfigTemplateContext,
    tool_config: Option<Value>,
) -> Result<ToolSpec> {
    let runtime = BrowserToolRuntime::new(config, BrowserToolConfig::from_value(tool_config)?);
    let schema = json!({
        "type": "object",
        "properties": {
            "action": {
                "type": "string",
                "enum": [
                    "open", "snapshot", "click", "dblclick", "fill", "type", "press",
                    "keyboard_type", "keyboard_inserttext", "hover", "focus", "check",
                    "uncheck", "select", "scroll", "scrollintoview", "wait", "get",
                    "eval", "screenshot", "pdf", "back", "forward", "reload",
                    "console", "errors", "highlight", "close"
                ],
                "description": "Browser operation to perform through agent-browser."
            },
            "url": {"type": "string", "description": "URL for action=open. Use open for all navigation."},
            "selector": {"type": "string", "description": "CSS selector or @ref from browser snapshot."},
            "text": {"type": "string", "description": "Text for fill/type/keyboard/eval actions."},
            "key": {"type": "string", "description": "Key for action=press, for example Enter, Tab, Control+a."},
            "value": {
                "description": "Value for select or generic command input.",
                "oneOf": [
                    {"type": "string"},
                    {"type": "array", "items": {"type": "string"}}
                ]
            },
            "direction": {
                "type": "string",
                "enum": ["up", "down", "left", "right"],
                "description": "Scroll direction."
            },
            "pixels": {"type": "integer", "description": "Scroll pixels."},
            "target": {"type": "string", "description": "Wait target: selector or milliseconds as string."},
            "ms": {"type": "integer", "description": "Wait duration in milliseconds."},
            "what": {
                "type": "string",
                "description": "Info type for action=get, such as text/html/value/title/url/count/box/styles/attr."
            },
            "attr": {"type": "string", "description": "Attribute name when action=get and what=attr."},
            "path": {
                "type": "string",
                "description": "Workspace-relative output path for screenshot/pdf. Defaults into the current Dolores session browser artifacts."
            },
            "interactive": {"type": "boolean", "description": "For snapshot: only interactive elements."},
            "compact": {"type": "boolean", "description": "For snapshot: remove empty structural elements."},
            "depth": {"type": "integer", "description": "For snapshot: tree depth limit."},
            "full": {"type": "boolean", "description": "For screenshot: full page capture."},
            "annotate": {"type": "boolean", "description": "For screenshot: annotated capture with labels."},
            "json_output": {"type": "boolean", "description": "Request agent-browser --json output."},
            "headed": {"type": "boolean", "description": "Show the browser window."},
            "ignore_https_errors": {"type": "boolean", "description": "Ignore HTTPS certificate errors."},
            "auto_connect": {"type": "boolean", "description": "Auto-discover and connect to a running Chrome."},
            "cdp": {"type": "string", "description": "Connect via Chrome DevTools Protocol port or URL."},
            "allowed_domains": {
                "oneOf": [
                    {"type": "string"},
                    {"type": "array", "items": {"type": "string"}}
                ],
                "description": "Restrict navigation domains for this call."
            },
            "max_output": {
                "type": "integer",
                "default": 20000,
                "description": "Max page output chars passed to agent-browser, capped at 50000."
            },
            "timeout_ms": {
                "type": "integer",
                "default": DEFAULT_TIMEOUT_MS,
                "description": "Dolores-side command timeout, capped at 120000."
            },
            "clear": {"type": "boolean", "description": "For console/errors: clear after reading."}
        },
        "required": ["action"]
    });
    let mut tool = ToolSpec::new(
        "browser",
        "Control a session-scoped browser through agent-browser. Navigate with action=\"open\" and url; Use snapshot to inspect @refs, then click/fill/type/press/get/screenshot as needed. Browser artifacts are kept under the current Dolores session.",
        schema,
        move |args: Value| {
            let runtime = runtime.clone();
            async move { run_browser_action(runtime, args).await }
        },
    );
    tool.is_readonly = false;
    Ok(tool)
}
