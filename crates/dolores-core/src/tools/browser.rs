use crate::config::ConfigTemplateContext;
use crate::tools::ToolSpec;
use crate::tools::workspace::resolve_under_workspace_async;
use crate::utils::AsPosixPath;
use anyhow::{Context, Result, anyhow, bail};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::Command;
use tokio::time::{Duration, timeout};
use uuid::Uuid;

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

async fn run_browser_action(runtime: BrowserToolRuntime, args: Value) -> Result<Value> {
    tokio::fs::create_dir_all(&runtime.profile_dir).await?;
    tokio::fs::create_dir_all(&runtime.screenshots_dir).await?;
    tokio::fs::create_dir_all(&runtime.downloads_dir).await?;

    let invocation = build_invocation(&runtime, &args).await?;
    let timeout_ms = browser_timeout_ms(&args, &invocation);
    let program = browser_program(&runtime);
    let mut command = Command::new(&program);
    command.args(&invocation.args);
    configure_browser_command(&mut command, &runtime, invocation.max_output_chars);

    let output = match timeout(Duration::from_millis(timeout_ms), command.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(exc)) => {
            return Ok(json!({
                "ok": false,
                "action": invocation.action,
                "error": exc.to_string(),
                "program": program,
                "args": invocation.args,
                "cwd": path_string(&runtime.workspace),
                "paths": browser_paths(&runtime),
            }));
        }
        Err(_) => {
            if invocation.action == "open" {
                return Ok(json!({
                    "ok": true,
                    "action": invocation.action,
                    "timed_out": true,
                    "warning": format!("agent-browser open did not exit within {}s; navigation may still have succeeded. Use browser snapshot/get/screenshot to inspect the current page.", timeout_ms / 1000),
                    "program": program,
                    "args": invocation.args,
                    "cwd": path_string(&runtime.workspace),
                    "session": runtime.session_name(),
                }));
            }
            return Ok(json!({
                "ok": false,
                "action": invocation.action,
                "error": format!("agent-browser timed out after {}s", timeout_ms / 1000),
                "program": program,
                "args": invocation.args,
                "cwd": path_string(&runtime.workspace),
                "paths": browser_paths(&runtime),
            }));
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let (stdout, stdout_truncated) = truncate(&stdout, STDOUT_LIMIT);
    let (stderr, stderr_truncated) = truncate(&stderr, STDERR_LIMIT);
    Ok(json!({
        "ok": output.status.success(),
        "action": invocation.action,
        "returncode": output.status.code().unwrap_or(-1),
        "program": program,
        "args": invocation.args,
        "cwd": path_string(&runtime.workspace),
        "session": runtime.session_name(),
        "artifact_path": invocation.artifact_path,
        "stdout": stdout,
        "stderr": stderr,
        "stdout_truncated": stdout_truncated,
        "stderr_truncated": stderr_truncated,
    }))
}

fn configure_browser_command(
    command: &mut Command,
    runtime: &BrowserToolRuntime,
    max_output_chars: u64,
) {
    command
        .current_dir(&runtime.workspace)
        .env("AGENT_BROWSER_SESSION", runtime.session_name())
        .env("AGENT_BROWSER_PROFILE", &runtime.profile_dir)
        .env("AGENT_BROWSER_SCREENSHOT_DIR", &runtime.screenshots_dir)
        .env("AGENT_BROWSER_DOWNLOAD_PATH", &runtime.downloads_dir)
        .env("AGENT_BROWSER_MAX_OUTPUT", max_output_chars.to_string())
        .env("AGENT_BROWSER_CONTENT_BOUNDARIES", "true")
        .env("AGENT_BROWSER_ARGS", browser_launch_args_env())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    command.kill_on_drop(true);
}

fn browser_timeout_ms(args: &Value, invocation: &BrowserInvocation) -> u64 {
    let default = if invocation.action == "open" {
        DEFAULT_OPEN_TIMEOUT_MS
    } else {
        DEFAULT_TIMEOUT_MS
    };
    number_arg(args, "timeout_ms", default, MAX_TIMEOUT_MS)
}

#[derive(Debug)]
struct BrowserInvocation {
    action: String,
    args: Vec<String>,
    artifact_path: Option<String>,
    max_output_chars: u64,
}

async fn build_invocation(runtime: &BrowserToolRuntime, args: &Value) -> Result<BrowserInvocation> {
    let action = required_str(args, "action")?.to_string();
    let max_output_chars = number_arg(
        args,
        "max_output",
        DEFAULT_MAX_OUTPUT_CHARS,
        MAX_OUTPUT_CHARS,
    );
    let mut cli = base_args(runtime, args, max_output_chars)?;
    let mut artifact_path = None;

    match action.as_str() {
        "open" => {
            cli.push("open".into());
            cli.push(required_str(args, "url")?.into());
        }
        "snapshot" => {
            cli.push("snapshot".into());
            if bool_arg_default(args, "interactive", true) {
                cli.push("--interactive".into());
            }
            if bool_arg(args, "compact") {
                cli.push("--compact".into());
            }
            if let Some(depth) = args.get("depth").and_then(Value::as_u64) {
                cli.push("--depth".into());
                cli.push(depth.to_string());
            }
            if let Some(selector) = args.get("selector").and_then(Value::as_str) {
                cli.push("--selector".into());
                cli.push(selector.into());
            }
        }
        "click" | "dblclick" | "hover" | "focus" | "check" | "uncheck" | "scrollintoview"
        | "highlight" => {
            cli.push(action.clone());
            cli.push(required_str(args, "selector")?.into());
        }
        "fill" | "type" => {
            cli.push(action.clone());
            cli.push(required_str(args, "selector")?.into());
            cli.push(required_str(args, "text")?.into());
        }
        "press" => {
            cli.push("press".into());
            cli.push(required_str(args, "key")?.into());
        }
        "keyboard_type" => {
            cli.push("keyboard".into());
            cli.push("type".into());
            cli.push(required_str(args, "text")?.into());
        }
        "keyboard_inserttext" => {
            cli.push("keyboard".into());
            cli.push("inserttext".into());
            cli.push(required_str(args, "text")?.into());
        }
        "select" => {
            cli.push("select".into());
            cli.push(required_str(args, "selector")?.into());
            cli.extend(string_values(args.get("value"))?);
        }
        "scroll" => {
            cli.push("scroll".into());
            cli.push(required_str(args, "direction")?.into());
            if let Some(pixels) = args.get("pixels").and_then(Value::as_i64) {
                cli.push(pixels.to_string());
            }
        }
        "wait" => {
            cli.push("wait".into());
            if let Some(ms) = args.get("ms").and_then(Value::as_u64) {
                cli.push(ms.to_string());
            } else {
                cli.push(required_str(args, "target")?.into());
            }
        }
        "get" => {
            cli.push("get".into());
            let what = required_str(args, "what")?;
            cli.push(what.into());
            if what == "attr" {
                cli.push(required_str(args, "attr")?.into());
            }
            if let Some(selector) = args.get("selector").and_then(Value::as_str) {
                cli.push(selector.into());
            }
        }
        "eval" => {
            cli.push("eval".into());
            cli.push(required_str(args, "text")?.into());
        }
        "screenshot" => {
            if bool_arg(args, "full") {
                cli.push("--full".into());
            }
            if bool_arg(args, "annotate") {
                cli.push("--annotate".into());
            }
            cli.push("screenshot".into());
            let path = output_path(runtime, args, "screenshots", "png").await?;
            artifact_path = Some(workspace_relative(&runtime.workspace, &path));
            cli.push(path_string(&path));
        }
        "pdf" => {
            cli.push("pdf".into());
            let path = output_path(runtime, args, "pdfs", "pdf").await?;
            artifact_path = Some(workspace_relative(&runtime.workspace, &path));
            cli.push(path_string(&path));
        }
        "back" | "forward" | "reload" | "close" => {
            cli.push(action.clone());
        }
        "console" | "errors" => {
            cli.push(action.clone());
            if bool_arg(args, "clear") {
                cli.push("--clear".into());
            }
        }
        "navigate" => {
            bail!("unknown browser action: navigate; use action=\"open\" with url to navigate")
        }
        other => bail!("unknown browser action: {other}"),
    }

    Ok(BrowserInvocation {
        action,
        args: cli,
        artifact_path,
        max_output_chars,
    })
}

fn base_args(
    runtime: &BrowserToolRuntime,
    args: &Value,
    _max_output_chars: u64,
) -> Result<Vec<String>> {
    let mut cli = Vec::new();
    if bool_arg(args, "json_output") {
        cli.push("--json".into());
    }
    if headed_arg(args, runtime.config.headed) {
        cli.push("--headed".into());
    }
    if bool_arg(args, "ignore_https_errors") {
        cli.push("--ignore-https-errors".into());
    }
    if bool_arg(args, "auto_connect") {
        cli.push("--auto-connect".into());
    }
    if let Some(cdp) = args.get("cdp").and_then(Value::as_str) {
        cli.push("--cdp".into());
        cli.push(cdp.into());
    }
    if let Some(domains) = allowed_domains(args.get("allowed_domains"))? {
        cli.push("--allowed-domains".into());
        cli.push(domains);
    }
    Ok(cli)
}

async fn output_path(
    runtime: &BrowserToolRuntime,
    args: &Value,
    default_subdir: &str,
    extension: &str,
) -> Result<PathBuf> {
    if let Some(path) = args.get("path").and_then(Value::as_str) {
        return resolve_under_workspace_async(&runtime.workspace, path).await;
    }
    let stamp = Utc::now().format("%Y%m%d_%H%M%S");
    let name = format!("{stamp}_{}.{}", Uuid::new_v4().simple(), extension);
    let dir = runtime.browser_dir.join(default_subdir);
    tokio::fs::create_dir_all(&dir).await?;
    Ok(dir.join(name))
}

fn required_str<'a>(args: &'a Value, name: &str) -> Result<&'a str> {
    args.get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| anyhow!("{name} is required"))
}

fn bool_arg(args: &Value, name: &str) -> bool {
    args.get(name).and_then(Value::as_bool).unwrap_or(false)
}

fn bool_arg_default(args: &Value, name: &str, default: bool) -> bool {
    args.get(name).and_then(Value::as_bool).unwrap_or(default)
}

fn headed_arg(args: &Value, default_headed: bool) -> bool {
    args.get("headed")
        .and_then(Value::as_bool)
        .unwrap_or(default_headed)
}

fn number_arg(args: &Value, name: &str, default: u64, max: u64) -> u64 {
    args.get(name)
        .and_then(Value::as_u64)
        .unwrap_or(default)
        .min(max)
}

fn string_values(value: Option<&Value>) -> Result<Vec<String>> {
    match value {
        Some(Value::String(text)) if !text.is_empty() => Ok(vec![text.clone()]),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .filter(|text| !text.is_empty())
                    .map(ToOwned::to_owned)
                    .ok_or_else(|| anyhow!("value array must contain only non-empty strings"))
            })
            .collect(),
        _ => bail!("value is required"),
    }
}

fn allowed_domains(value: Option<&Value>) -> Result<Option<String>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(Some(text.clone())),
        Some(Value::Array(items)) => {
            let domains = items
                .iter()
                .map(|item| {
                    item.as_str()
                        .filter(|text| !text.trim().is_empty())
                        .map(str::to_string)
                        .ok_or_else(|| anyhow!("allowed_domains must contain only strings"))
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(Some(domains.join(",")))
        }
        _ => bail!("allowed_domains must be a string or string array"),
    }
}

fn browser_program(runtime: &BrowserToolRuntime) -> String {
    if let Some(program) = runtime
        .config
        .program
        .as_deref()
        .map(str::trim)
        .filter(|program| !program.is_empty())
    {
        return program.to_string();
    }
    std::env::var("DOLORES_AGENT_BROWSER")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "agent-browser".to_string())
}

fn browser_launch_args_env() -> String {
    let args = std::env::var("AGENT_BROWSER_ARGS")
        .ok()
        .map(|value| {
            value
                .split([',', '\n'])
                .map(str::trim)
                .filter(|arg| !arg.is_empty())
                .map(ToOwned::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    args.join(",")
}

fn browser_paths(runtime: &BrowserToolRuntime) -> Value {
    json!({
        "browser_dir": workspace_relative(&runtime.workspace, &runtime.browser_dir),
        "profile": workspace_relative(&runtime.workspace, &runtime.profile_dir),
        "screenshots": workspace_relative(&runtime.workspace, &runtime.screenshots_dir),
        "downloads": workspace_relative(&runtime.workspace, &runtime.downloads_dir),
        "session_dir": workspace_relative(&runtime.workspace, &runtime.session_dir),
    })
}

fn path_string(path: &Path) -> String {
    normalize_windows_verbatim_path(path.to_path_buf()).as_posix_path()
}

fn workspace_relative(workspace: &Path, path: &Path) -> String {
    let workspace = normalize_windows_verbatim_path(workspace.to_path_buf());
    let path = normalize_windows_verbatim_path(path.to_path_buf());
    path.strip_prefix(&workspace)
        .unwrap_or(&path)
        .as_posix_path()
}

fn normalize_windows_verbatim_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path
}

fn truncate(text: &str, max_len: usize) -> (String, bool) {
    if text.len() <= max_len {
        (text.to_string(), false)
    } else {
        let mut out = text.chars().take(max_len).collect::<String>();
        out.push_str("\n... (truncated)");
        (out, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_context(root: &Path) -> ConfigTemplateContext {
        let workspace = root.join("workspace");
        let session_dir = root.join("data/sessions/sid123");
        ConfigTemplateContext {
            data_home: root.join("data"),
            workspace: workspace.clone(),
            config_dir: workspace.join(".dolores"),
            exe_dir: root.join("bin"),
            session_id: "sid123".into(),
            session_dir: session_dir.clone(),
            private_dir: session_dir.join("private"),
            process_dir: session_dir.join("processes"),
        }
    }

    #[tokio::test]
    async fn browser_open_builds_session_scoped_invocation() {
        let tmp = tempfile::tempdir().unwrap();
        let runtime =
            BrowserToolRuntime::new(test_context(tmp.path()), BrowserToolConfig::default());
        let invocation = build_invocation(
            &runtime,
            &json!({
                "action": "open",
                "url": "https://example.com",
                "allowed_domains": ["example.com"],
                "max_output": 999999
            }),
        )
        .await
        .unwrap();
        assert_eq!(invocation.action, "open");
        assert!(invocation.args.contains(&"--allowed-domains".to_string()));
        assert!(invocation.args.contains(&"example.com".to_string()));
        assert!(
            invocation
                .args
                .ends_with(&["open".into(), "https://example.com".into()])
        );
        assert_eq!(invocation.max_output_chars, MAX_OUTPUT_CHARS);
    }

    #[tokio::test]
    async fn browser_screenshot_defaults_under_session_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let runtime =
            BrowserToolRuntime::new(test_context(tmp.path()), BrowserToolConfig::default());
        let invocation = build_invocation(&runtime, &json!({"action": "screenshot"}))
            .await
            .unwrap();
        let artifact = invocation.artifact_path.unwrap();
        let expected_dir =
            path_string(&tmp.path().join("data/sessions/sid123/browser/screenshots"));
        assert!(artifact.starts_with(&expected_dir), "{artifact}");
        assert!(artifact.ends_with(".png"));
        assert!(
            invocation.args.iter().any(|arg| arg == &artifact),
            "{:?}",
            invocation.args
        );
        assert!(!tmp.path().join("workspace/.dolores/sessions").exists());
    }

    #[tokio::test]
    async fn browser_output_path_rejects_workspace_escape() {
        let tmp = tempfile::tempdir().unwrap();
        let runtime =
            BrowserToolRuntime::new(test_context(tmp.path()), BrowserToolConfig::default());
        let err = build_invocation(
            &runtime,
            &json!({"action": "screenshot", "path": "../outside.png"}),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("escapes workspace"));
    }

    #[test]
    fn browser_tool_schema_contains_snapshot_action() {
        let tmp = tempfile::tempdir().unwrap();
        let tool = create_browser_tool(test_context(tmp.path()), None).unwrap();
        assert_eq!(tool.name, "browser");
        assert!(tool.help.contains("action=\"open\""));
        assert!(
            tool.input_schema["properties"]["action"]["enum"]
                .as_array()
                .unwrap()
                .contains(&json!("snapshot"))
        );
        assert!(
            !tool.input_schema["properties"]["action"]["enum"]
                .as_array()
                .unwrap()
                .contains(&json!("navigate"))
        );
    }

    #[tokio::test]
    async fn browser_config_headed_adds_cli_flag_by_default() {
        let tmp = tempfile::tempdir().unwrap();
        let runtime = BrowserToolRuntime::new(
            test_context(tmp.path()),
            BrowserToolConfig {
                headed: true,
                ..Default::default()
            },
        );
        let invocation = build_invocation(
            &runtime,
            &json!({"action": "open", "url": "https://example.com"}),
        )
        .await
        .unwrap();
        assert!(invocation.args.contains(&"--headed".to_string()));
    }

    #[tokio::test]
    async fn browser_call_can_override_config_headed() {
        let tmp = tempfile::tempdir().unwrap();
        let runtime = BrowserToolRuntime::new(
            test_context(tmp.path()),
            BrowserToolConfig {
                headed: true,
                ..Default::default()
            },
        );
        let invocation = build_invocation(
            &runtime,
            &json!({"action": "open", "url": "https://example.com", "headed": false}),
        )
        .await
        .unwrap();
        assert!(!invocation.args.contains(&"--headed".to_string()));
    }

    #[tokio::test]
    async fn browser_snapshot_defaults_to_interactive() {
        let tmp = tempfile::tempdir().unwrap();
        let runtime =
            BrowserToolRuntime::new(test_context(tmp.path()), BrowserToolConfig::default());
        let invocation = build_invocation(&runtime, &json!({"action": "snapshot"}))
            .await
            .unwrap();
        assert!(invocation.args.contains(&"--interactive".to_string()));

        let invocation = build_invocation(
            &runtime,
            &json!({"action": "snapshot", "interactive": false}),
        )
        .await
        .unwrap();
        assert!(!invocation.args.contains(&"--interactive".to_string()));
    }

    #[tokio::test]
    async fn browser_open_uses_shorter_default_timeout() {
        let tmp = tempfile::tempdir().unwrap();
        let runtime =
            BrowserToolRuntime::new(test_context(tmp.path()), BrowserToolConfig::default());
        let invocation = build_invocation(
            &runtime,
            &json!({"action": "open", "url": "https://example.com"}),
        )
        .await
        .unwrap();
        assert_eq!(
            browser_timeout_ms(&json!({}), &invocation),
            DEFAULT_OPEN_TIMEOUT_MS
        );
        assert_eq!(
            browser_timeout_ms(&json!({"timeout_ms": 42_000}), &invocation),
            42_000
        );
    }

    #[test]
    fn browser_program_prefers_configured_program() {
        let tmp = tempfile::tempdir().unwrap();
        let runtime = BrowserToolRuntime::new(
            test_context(tmp.path()),
            BrowserToolConfig {
                program: Some("D:/tools/agent-browser.exe".into()),
                ..Default::default()
            },
        );
        assert_eq!(browser_program(&runtime), "D:/tools/agent-browser.exe");
    }
}
