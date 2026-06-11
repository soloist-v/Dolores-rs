use crate::tools::ToolSpec;
use crate::utils::AsPosixPath;
use anyhow::{Context, Result, anyhow, bail};
use pfs_common::types::{Pid, ProcessInfo, ProcessState, SpawnArgs, format_pid, parse_pid};
use pfs_server::ProcessManager;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio::time::{Duration, timeout};

const MAX_ACTIVE_PROCESSES: usize = 8;
const DEFAULT_TAIL_BYTES: u64 = 8_000;
const MAX_TAIL_BYTES: u64 = 32_000;
const DEFAULT_WAIT_MS: u64 = 500;
const MAX_WAIT_MS: u64 = 300_000;
const MAX_EXPECT_PATTERN_CHARS: usize = 4_096;
const EXPECT_POLL_MS: u64 = 50;

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct PfsToolConfig {
    pub max_active_processes: usize,
    pub default_tail_bytes: u64,
    pub max_tail_bytes: u64,
    pub default_wait_ms: u64,
    pub max_wait_ms: u64,
}

impl Default for PfsToolConfig {
    fn default() -> Self {
        Self {
            max_active_processes: MAX_ACTIVE_PROCESSES,
            default_tail_bytes: DEFAULT_TAIL_BYTES,
            max_tail_bytes: MAX_TAIL_BYTES,
            default_wait_ms: DEFAULT_WAIT_MS,
            max_wait_ms: MAX_WAIT_MS,
        }
    }
}

impl PfsToolConfig {
    fn from_value(value: Option<Value>) -> Result<Self> {
        let config = match value {
            Some(value) => serde_json::from_value(value)
                .context("terminal builtin config must be an object with numeric limit fields")?,
            None => Self::default(),
        };
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        if self.max_active_processes == 0 {
            bail!("terminal config max_active_processes must be greater than 0");
        }
        if self.max_tail_bytes == 0 {
            bail!("terminal config max_tail_bytes must be greater than 0");
        }
        if self.default_tail_bytes == 0 {
            bail!("terminal config default_tail_bytes must be greater than 0");
        }
        if self.default_tail_bytes > self.max_tail_bytes {
            bail!("terminal config default_tail_bytes must be <= max_tail_bytes");
        }
        if self.default_wait_ms > self.max_wait_ms {
            bail!("terminal config default_wait_ms must be <= max_wait_ms");
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct PfsToolRuntime {
    manager: Arc<ProcessManager>,
    workspace: PathBuf,
    process_dir: PathBuf,
    proc_base: String,
    config: PfsToolConfig,
    liveness_sweeper: Arc<Mutex<Option<JoinHandle<()>>>>,
    shutdown_started: Arc<Mutex<bool>>,
}

impl PfsToolRuntime {
    pub async fn create(workspace: PathBuf, process_dir: PathBuf) -> Result<Self> {
        let workspace = normalize_windows_verbatim_path(tokio::fs::canonicalize(&workspace).await?);
        tokio::fs::create_dir_all(&process_dir).await?;
        let process_dir =
            normalize_windows_verbatim_path(tokio::fs::canonicalize(&process_dir).await?);
        let manager = Arc::new(ProcessManager::new());
        let liveness_sweeper = manager.spawn_liveness_sweeper();
        Ok(Self {
            manager,
            workspace,
            proc_base: process_dir.to_string_lossy().to_string(),
            process_dir,
            config: PfsToolConfig::default(),
            liveness_sweeper: Arc::new(Mutex::new(Some(liveness_sweeper))),
            shutdown_started: Arc::new(Mutex::new(false)),
        })
    }

    pub async fn shutdown_graceful(&self) {
        {
            let mut started = self.shutdown_started.lock().await;
            if *started {
                return;
            }
            *started = true;
        }
        self.manager.shutdown_graceful().await;
        if let Some(handle) = self.liveness_sweeper.lock().await.take() {
            handle.abort();
        }
    }

    pub fn process_dir(&self) -> &Path {
        &self.process_dir
    }

    fn with_config(mut self, config: PfsToolConfig) -> Self {
        self.config = config;
        self
    }

    #[cfg(test)]
    async fn active_process_count(&self) -> usize {
        self.manager.list(Some(&self.proc_base)).await.len()
    }
}

pub fn create_terminal_tool(runtime: PfsToolRuntime, config: Option<Value>) -> Result<ToolSpec> {
    let runtime = runtime.with_config(PfsToolConfig::from_value(config)?);
    let cfg = &runtime.config;
    let schema = json!({
        "type": "object",
        "properties": {
            "action": {
                "type": "string",
                "enum": ["spawn", "send", "wait", "key", "tail", "status", "list", "stop", "resize"],
                "description": "Terminal session operation to perform. This is not a shell command."
            },
            "pid": {"type": "string", "description": "Terminal session pid returned by spawn."},
            "exe": {"type": "string", "description": "Executable to spawn, including terminal-like shells such as cmd.exe, powershell.exe, pwsh, bash, sh, ssh, python, or node."},
            "args": {"type": "array", "items": {"type": "string"}, "default": []},
            "cwd": {"type": "string", "description": "Workspace-relative cwd or absolute cwd under workspace."},
            "env": {
                "type": "object",
                "additionalProperties": {"type": "string"},
                "description": "Environment variables for action=spawn, for example {\"SSHPASS\":\"secret\"}. Values must be strings."
            },
            "name": {"type": "string"},
            "input": {"type": "string", "description": "Text to send to stdin. Required for action=send. send will optionally wait, then return a stdout tail snapshot. To submit a line, include a trailing newline in input or provide key=\"enter\"."},
            "expect": {"type": "string", "description": format!("For action=send or wait: wait for this case-sensitive literal text in new stdout, then return early. Use an empty string to wait without matching an expectation. Waiting also ends if the process exits. Max {} chars. Mutually exclusive with expect_regex.", MAX_EXPECT_PATTERN_CHARS)},
            "expect_regex": {"type": "string", "description": format!("For action=send or wait: wait for this regular expression in new stdout, then return early. Waiting also ends if the process exits. Max {} chars. Use inline flags such as (?i) for case-insensitive matching. Mutually exclusive with expect.", MAX_EXPECT_PATTERN_CHARS)},
            "key": {
                "type": "string",
                "enum": ["ctrl-c", "ctrl-d", "ctrl-z", "ctrl-backslash", "enter", "tab", "escape", "backspace"],
                "description": "Terminal key to send for action=key, or after input for action=send. Control keys are sent as PTY control bytes."
            },
            "bytes": {"type": "integer", "description": format!("Maximum bytes to tail/read. Default {} bytes, max {} bytes.", cfg.default_tail_bytes, cfg.max_tail_bytes)},
            "lines": {"type": "integer", "description": "Return only the last N lines from the selected tail window."},
            "since_offset": {"type": "integer", "description": "Read stdout from this byte offset."},
            "signal": {"type": "integer", "description": "Optional stop signal on Unix."},
            "rows": {"type": "integer", "default": 24},
            "cols": {"type": "integer", "default": 80},
            "wait_ms": {"type": "integer", "description": format!("For action=spawn, send, wait, or key: maximum wait before returning a stdout tail snapshot. spawn returns early when the process exits; send and wait return early when an expectation matches or the process exits. Default {}ms, max {}ms.", cfg.default_wait_ms, cfg.max_wait_ms)}
        },
        "required": ["action"]
    });
    let mut tool = ToolSpec::new(
        "terminal",
        format!(
            "Manage session-scoped terminal-like processes that need interaction, long-running background execution, or persistence across tool calls. Use terminal to start cmd.exe, PowerShell/pwsh, bash/sh, SSH sessions, REPLs, development servers, build tasks, and log-producing services instead of blocking shell_command. Do not run `terminal` inside shell_command; call this tool directly with JSON such as {{\"action\":\"spawn\",\"exe\":\"powershell.exe\"}} or {{\"action\":\"spawn\",\"exe\":\"bash\"}}. Use send to write input, optionally followed by key such as enter, wait to observe new output without writing, and tail to read existing output immediately. Other actions are spawn/key/status/list/stop/resize. Use rg_processes or read_file on returned paths for large output. Maximum active processes: {}.",
            cfg.max_active_processes
        ),
        schema,
        move |args: Value| {
            let runtime = runtime.clone();
            async move { run_pfs_action(runtime, args).await }
        },
    );
    tool.is_readonly = false;
    Ok(tool)
}

async fn run_pfs_action(runtime: PfsToolRuntime, args: Value) -> Result<Value> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("action is required"))?;
    match action {
        "spawn" => spawn(runtime, args).await,
        "send" => send(runtime, args).await,
        "wait" => wait(runtime, args).await,
        "key" => key(runtime, args).await,
        "tail" => tail(runtime, args).await,
        "status" => status(runtime, args).await,
        "list" => list(runtime).await,
        "stop" => stop(runtime, args).await,
        "resize" => resize(runtime, args).await,
        other => Ok(
            json!({"ok": false, "action": other, "error": format!("unknown terminal action: {other}")}),
        ),
    }
}

async fn spawn(runtime: PfsToolRuntime, args: Value) -> Result<Value> {
    let active = runtime.manager.list(Some(&runtime.proc_base)).await;
    if active.len() >= runtime.config.max_active_processes {
        return Ok(json!({
            "ok": false,
            "action": "spawn",
            "error": format!("maximum active process count ({}) reached", runtime.config.max_active_processes)
        }));
    }
    let exe = args
        .get("exe")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("exe is required for terminal spawn"))?
        .to_string();
    let cmd_args = args
        .get("args")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    item.as_str()
                        .map(ToOwned::to_owned)
                        .ok_or_else(|| anyhow!("args must contain only strings"))
                })
                .collect::<Result<Vec<_>>>()
        })
        .transpose()?
        .unwrap_or_default();
    let cwd =
        resolve_spawn_cwd(&runtime.workspace, args.get("cwd").and_then(Value::as_str)).await?;
    let envs = parse_env(args.get("env"))?;
    let rows = bounded_u16(args.get("rows").and_then(Value::as_u64), 24);
    let cols = bounded_u16(args.get("cols").and_then(Value::as_u64), 80);
    let spawn_args = SpawnArgs {
        exe,
        args: cmd_args,
        envs,
        cwd: Some(cwd.to_string_lossy().to_string()),
        name: args
            .get("name")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        rows,
        cols,
    };
    let (pid, os_pid, _) = runtime
        .manager
        .spawn(&runtime.proc_base, spawn_args)
        .await
        .context("failed to spawn terminal process")?;
    let waited = wait_for_output(&runtime, pid, &args, None, 0).await?;
    let stdout_path = pid_stdout_path(&runtime.process_dir, pid).await?;
    let proc_dir = stdout_path
        .parent()
        .ok_or_else(|| anyhow!("stdout path has no parent for pid {}", format_pid(pid)))?;
    let tail = wait_and_tail(&runtime.config, &stdout_path, 0, &args).await?;
    Ok(json!({
        "ok": true,
        "action": "spawn",
        "pid": format_pid(pid),
        "os_pid": os_pid,
        "proc_dir": path_ref(&runtime.workspace, proc_dir),
        "paths": process_paths(&runtime.workspace, proc_dir),
        "process_state": waited.process_info.as_ref().map(|info| &info.state),
        "exit_code": waited.process_info.as_ref().and_then(|info| info.exit_code),
        "tail": tail,
    }))
}

async fn send(runtime: PfsToolRuntime, args: Value) -> Result<Value> {
    let pid = required_pid(&args)?;
    let input = args
        .get("input")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("input is required for terminal send"))?;
    let stdout_path = pid_stdout_path(&runtime.process_dir, pid).await?;
    let expect = parse_expect(args.get("expect"), args.get("expect_regex"))?;
    let expect_start_offset = if expect.is_some() {
        stdout_len(&stdout_path).await?
    } else {
        0
    };
    let ok = runtime
        .manager
        .send(&runtime.proc_base, pid, input.as_bytes().to_vec())
        .await;
    if !ok {
        return Ok(json!({"ok": false, "action": "send", "pid": format_pid(pid)}));
    }
    let key_name = args.get("key").and_then(Value::as_str);
    if let Some(key_name) = key_name {
        let bytes = key_bytes(key_name)?;
        let ok = runtime
            .manager
            .send(&runtime.proc_base, pid, bytes.to_vec())
            .await;
        if !ok {
            return Ok(
                json!({"ok": false, "action": "send", "pid": format_pid(pid), "key": key_name}),
            );
        }
    }
    let waited =
        wait_for_output(&runtime, pid, &args, expect.as_ref(), expect_start_offset).await?;
    let stdout_path = pid_stdout_path(&runtime.process_dir, pid).await?;
    let tail = wait_and_tail(&runtime.config, &stdout_path, 0, &args).await?;
    Ok(json!({
        "ok": true,
        "action": "send",
        "pid": format_pid(pid),
        "path": path_ref(&runtime.workspace, &stdout_path),
        "timed_out": waited.timed_out,
        "expect": waited.expect_result,
        "key": key_name,
        "process_state": waited.process_info.as_ref().map(|info| &info.state),
        "exit_code": waited.process_info.as_ref().and_then(|info| info.exit_code),
        "tail": tail,
    }))
}

async fn wait(runtime: PfsToolRuntime, args: Value) -> Result<Value> {
    let pid = required_pid(&args)?;
    let stdout_path = pid_stdout_path(&runtime.process_dir, pid).await?;
    let expect = parse_expect(args.get("expect"), args.get("expect_regex"))?;
    let expect_start_offset = if expect.is_some() {
        stdout_len(&stdout_path).await?
    } else {
        0
    };
    let waited =
        wait_for_output(&runtime, pid, &args, expect.as_ref(), expect_start_offset).await?;
    let stdout_path = pid_stdout_path(&runtime.process_dir, pid).await?;
    let tail = wait_and_tail(&runtime.config, &stdout_path, 0, &args).await?;
    Ok(json!({
        "ok": true,
        "action": "wait",
        "pid": format_pid(pid),
        "path": path_ref(&runtime.workspace, &stdout_path),
        "timed_out": waited.timed_out,
        "expect": waited.expect_result,
        "process_state": waited.process_info.as_ref().map(|info| &info.state),
        "exit_code": waited.process_info.as_ref().and_then(|info| info.exit_code),
        "tail": tail,
    }))
}

async fn key(runtime: PfsToolRuntime, args: Value) -> Result<Value> {
    let pid = required_pid(&args)?;
    let key_name = args
        .get("key")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("key is required for terminal key"))?;
    let bytes = key_bytes(key_name)?;
    let ok = runtime
        .manager
        .send(&runtime.proc_base, pid, bytes.to_vec())
        .await;
    if !ok {
        return Ok(json!({"ok": false, "action": "key", "pid": format_pid(pid), "key": key_name}));
    }
    let stdout_path = pid_stdout_path(&runtime.process_dir, pid).await?;
    let tail = wait_and_tail(
        &runtime.config,
        &stdout_path,
        wait_ms_arg(&runtime.config, &args),
        &args,
    )
    .await?;
    Ok(json!({
        "ok": true,
        "action": "key",
        "pid": format_pid(pid),
        "key": key_name,
        "path": path_ref(&runtime.workspace, &stdout_path),
        "tail": tail,
    }))
}

async fn tail(runtime: PfsToolRuntime, args: Value) -> Result<Value> {
    let pid = required_pid(&args)?;
    let stdout_path = pid_stdout_path(&runtime.process_dir, pid).await?;
    let (bytes, lines, since_offset) = tail_args(&runtime.config, &args);
    let tail = tail_file(&runtime.config, &stdout_path, bytes, lines, since_offset).await?;
    Ok(json!({
        "ok": true,
        "action": "tail",
        "pid": format_pid(pid),
        "path": path_ref(&runtime.workspace, &stdout_path),
        "tail": tail,
    }))
}

async fn status(runtime: PfsToolRuntime, args: Value) -> Result<Value> {
    let pid = required_pid(&args)?;
    let info = runtime.manager.get_status(&runtime.proc_base, pid).await;
    Ok(json!({"ok": info.is_some(), "action": "status", "pid": format_pid(pid), "info": info}))
}

async fn list(runtime: PfsToolRuntime) -> Result<Value> {
    let processes = runtime.manager.list(Some(&runtime.proc_base)).await;
    Ok(json!({"ok": true, "action": "list", "processes": processes}))
}

async fn stop(runtime: PfsToolRuntime, args: Value) -> Result<Value> {
    let pid = required_pid(&args)?;
    let signal = args.get("signal").and_then(Value::as_i64).map(|v| v as i32);
    let ok = runtime.manager.kill(&runtime.proc_base, pid, signal).await;
    Ok(json!({"ok": ok, "action": "stop", "pid": format_pid(pid)}))
}

async fn resize(runtime: PfsToolRuntime, args: Value) -> Result<Value> {
    let pid = required_pid(&args)?;
    let rows = bounded_u16(args.get("rows").and_then(Value::as_u64), 24);
    let cols = bounded_u16(args.get("cols").and_then(Value::as_u64), 80);
    let ok = runtime
        .manager
        .resize(&runtime.proc_base, pid, rows, cols)
        .await;
    Ok(json!({"ok": ok, "action": "resize", "pid": format_pid(pid), "rows": rows, "cols": cols}))
}

async fn resolve_spawn_cwd(workspace: &Path, cwd: Option<&str>) -> Result<PathBuf> {
    match cwd {
        Some(value) if Path::new(value).is_absolute() => {
            let resolved = normalize_windows_verbatim_path(
                tokio::fs::canonicalize(value)
                    .await
                    .with_context(|| format!("cwd does not exist: {value}"))?,
            );
            let workspace =
                normalize_windows_verbatim_path(tokio::fs::canonicalize(workspace).await?);
            if !resolved.starts_with(&workspace) {
                bail!("cwd escapes workspace: {}", resolved.display());
            }
            Ok(resolved)
        }
        Some(value) => {
            let candidate = workspace.join(value);
            let resolved = normalize_windows_verbatim_path(
                tokio::fs::canonicalize(&candidate)
                    .await
                    .with_context(|| format!("cwd does not exist: {}", candidate.display()))?,
            );
            let workspace =
                normalize_windows_verbatim_path(tokio::fs::canonicalize(workspace).await?);
            if !resolved.starts_with(&workspace) {
                bail!("cwd escapes workspace: {}", resolved.display());
            }
            Ok(resolved)
        }
        None => tokio::fs::canonicalize(workspace)
            .await
            .map(normalize_windows_verbatim_path)
            .map_err(Into::into),
    }
}

fn parse_env(value: Option<&Value>) -> Result<Vec<(String, String)>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let obj = value
        .as_object()
        .ok_or_else(|| anyhow!("env must be an object of string values"))?;
    obj.iter()
        .map(|(key, value)| {
            value
                .as_str()
                .map(|value| (key.clone(), value.to_string()))
                .ok_or_else(|| anyhow!("env.{key} must be a string"))
        })
        .collect()
}

fn required_pid(args: &Value) -> Result<Pid> {
    let text = args
        .get("pid")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("pid is required"))?;
    parse_pid(text).map_err(|err| anyhow!(err))
}

fn bounded_u16(value: Option<u64>, default: u16) -> u16 {
    value.unwrap_or(default as u64).min(u16::MAX as u64) as u16
}

fn wait_ms_arg(config: &PfsToolConfig, args: &Value) -> u64 {
    args.get("wait_ms")
        .and_then(Value::as_u64)
        .unwrap_or(config.default_wait_ms)
        .min(config.max_wait_ms)
}

#[derive(Debug)]
struct ExpectPattern {
    regex: Regex,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
struct ExpectMatch {
    text: String,
    start: u64,
    end: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
struct ExpectResult {
    start_offset: u64,
    match_count: usize,
    first_match: Option<ExpectMatch>,
    last_match: Option<ExpectMatch>,
}

fn parse_expect(
    expect: Option<&Value>,
    expect_regex: Option<&Value>,
) -> Result<Option<ExpectPattern>> {
    match (expect, expect_regex) {
        (Some(_), Some(_)) => bail!("expect and expect_regex are mutually exclusive"),
        (Some(value), None) => {
            let text = value
                .as_str()
                .ok_or_else(|| anyhow!("expect must be a string"))?;
            if text.is_empty() {
                return Ok(None);
            }
            build_literal_expect(text).map(Some)
        }
        (None, Some(value)) => {
            let pattern = value
                .as_str()
                .ok_or_else(|| anyhow!("expect_regex must be a string"))?;
            build_regex_expect(pattern).map(Some)
        }
        (None, None) => Ok(None),
    }
}

fn build_literal_expect(text: &str) -> Result<ExpectPattern> {
    validate_expect_pattern(text)?;
    compile_expect_regex(&regex::escape(text))
}

fn build_regex_expect(pattern: &str) -> Result<ExpectPattern> {
    validate_expect_pattern(pattern)?;
    compile_expect_regex(pattern)
}

fn compile_expect_regex(pattern: &str) -> Result<ExpectPattern> {
    let regex = Regex::new(pattern).with_context(|| "invalid expect_regex")?;
    Ok(ExpectPattern { regex })
}

fn validate_expect_pattern(pattern: &str) -> Result<()> {
    if pattern.is_empty() {
        bail!("expect pattern must not be empty");
    }
    if pattern.chars().count() > MAX_EXPECT_PATTERN_CHARS {
        bail!(
            "expect pattern is too long; max {} chars",
            MAX_EXPECT_PATTERN_CHARS
        );
    }
    Ok(())
}

struct OutputWaitResult {
    expect_result: Option<ExpectResult>,
    timed_out: bool,
    process_info: Option<ProcessInfo>,
}

async fn wait_for_output(
    runtime: &PfsToolRuntime,
    pid: Pid,
    args: &Value,
    expect: Option<&ExpectPattern>,
    expect_start_offset: u64,
) -> Result<OutputWaitResult> {
    let wait_ms = wait_ms_arg(&runtime.config, args);
    let deadline = tokio::time::Instant::now() + Duration::from_millis(wait_ms);
    loop {
        let expect_result = if let Some(expect) = expect {
            Some(scan_pid_expect(&runtime.process_dir, pid, expect_start_offset, expect).await?)
        } else {
            None
        };
        let process_info = runtime.manager.get_status(&runtime.proc_base, pid).await;
        let process_ended = process_info
            .as_ref()
            .is_some_and(|info| info.state != ProcessState::Running);
        let matched = expect_result
            .as_ref()
            .is_some_and(|result| result.match_count > 0);
        let now = tokio::time::Instant::now();
        if matched || process_ended || wait_ms == 0 || now >= deadline {
            return Ok(OutputWaitResult {
                expect_result,
                timed_out: expect.is_some() && !matched && !process_ended && wait_ms > 0,
                process_info,
            });
        }
        let remaining = deadline.saturating_duration_since(now);
        tokio::time::sleep(remaining.min(Duration::from_millis(EXPECT_POLL_MS))).await;
    }
}

async fn scan_pid_expect(
    process_dir: &Path,
    pid: Pid,
    start_offset: u64,
    expect: &ExpectPattern,
) -> Result<ExpectResult> {
    let path = pid_stdout_path(process_dir, pid).await?;
    match scan_expect(&path, start_offset, expect).await {
        Ok(result) => Ok(result),
        Err(first_error) => {
            let retry_path = pid_stdout_path(process_dir, pid).await?;
            if retry_path == path {
                Err(first_error)
            } else {
                scan_expect(&retry_path, start_offset, expect).await
            }
        }
    }
}

async fn scan_expect(
    path: &Path,
    start_offset: u64,
    expect: &ExpectPattern,
) -> Result<ExpectResult> {
    let content = read_stdout_from_offset(path, start_offset).await?;
    let result = scan_expect_text(&content, start_offset, expect, None);
    if result.match_count > 0 {
        return Ok(result);
    }
    let (plain, mapping) = strip_terminal_controls(&content);
    if plain.len() != content.len() {
        return Ok(scan_expect_text(
            &plain,
            start_offset,
            expect,
            Some(&mapping),
        ));
    }
    Ok(result)
}

fn scan_expect_text(
    content: &str,
    start_offset: u64,
    expect: &ExpectPattern,
    raw_mapping: Option<&[usize]>,
) -> ExpectResult {
    let mut match_count = 0usize;
    let mut first_match = None;
    let mut last_match = None;
    for mat in expect.regex.find_iter(&content) {
        let (start, end) = match raw_mapping {
            Some(mapping) => mapped_match_offsets(mapping, mat.start(), mat.end(), start_offset),
            None => (
                start_offset + mat.start() as u64,
                start_offset + mat.end() as u64,
            ),
        };
        let item = ExpectMatch {
            text: truncate_match_text(mat.as_str()),
            start,
            end,
        };
        if first_match.is_none() {
            first_match = Some(item.clone());
        }
        last_match = Some(item);
        match_count += 1;
    }
    ExpectResult {
        start_offset,
        match_count,
        first_match,
        last_match,
    }
}

fn mapped_match_offsets(
    mapping: &[usize],
    start: usize,
    end: usize,
    start_offset: u64,
) -> (u64, u64) {
    if mapping.is_empty() {
        return (start_offset, start_offset);
    }
    let mapped_start = mapping
        .get(start)
        .copied()
        .unwrap_or_else(|| *mapping.last().unwrap());
    let mapped_end = if end == 0 {
        mapped_start
    } else {
        mapping
            .get(end.saturating_sub(1))
            .copied()
            .map(|value| value + 1)
            .unwrap_or_else(|| mapping.last().copied().unwrap() + 1)
    };
    (
        start_offset + mapped_start as u64,
        start_offset + mapped_end as u64,
    )
}

fn strip_terminal_controls(input: &str) -> (String, Vec<usize>) {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut mapping = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == 0x1b {
            index = skip_escape_sequence(bytes, index);
            continue;
        }
        if bytes[index] == 0x07 {
            index += 1;
            continue;
        }
        out.push(bytes[index]);
        mapping.push(index);
        index += 1;
    }
    (String::from_utf8_lossy(&out).to_string(), mapping)
}

fn skip_escape_sequence(bytes: &[u8], index: usize) -> usize {
    let Some(next) = bytes.get(index + 1).copied() else {
        return index + 1;
    };
    match next {
        b'[' => {
            let mut pos = index + 2;
            while pos < bytes.len() {
                if (0x40..=0x7e).contains(&bytes[pos]) {
                    return pos + 1;
                }
                pos += 1;
            }
            bytes.len()
        }
        b']' => {
            let mut pos = index + 2;
            while pos < bytes.len() {
                if bytes[pos] == 0x07 {
                    return pos + 1;
                }
                if bytes[pos] == 0x1b && bytes.get(pos + 1) == Some(&b'\\') {
                    return pos + 2;
                }
                pos += 1;
            }
            bytes.len()
        }
        b'(' | b')' | b'*' | b'+' | b'-' | b'.' | b'/' => (index + 3).min(bytes.len()),
        _ => (index + 2).min(bytes.len()),
    }
}

async fn stdout_len(path: &Path) -> Result<u64> {
    Ok(match tokio::fs::metadata(path).await {
        Ok(metadata) => metadata.len(),
        Err(_) => 0,
    })
}

async fn read_stdout_from_offset(path: &Path, start_offset: u64) -> Result<String> {
    let mut file = match tokio::fs::File::open(path).await {
        Ok(file) => file,
        Err(_) => return Ok(String::new()),
    };
    let len = file.metadata().await?.len();
    let start = start_offset.min(len);
    file.seek(std::io::SeekFrom::Start(start)).await?;
    let mut buf = Vec::with_capacity((len - start).min(64 * 1024) as usize);
    timeout(Duration::from_secs(5), file.read_to_end(&mut buf)).await??;
    Ok(String::from_utf8_lossy(&buf).to_string())
}

fn truncate_match_text(text: &str) -> String {
    const MAX_MATCH_TEXT_CHARS: usize = 256;
    let mut out = text.chars().take(MAX_MATCH_TEXT_CHARS).collect::<String>();
    if text.chars().count() > MAX_MATCH_TEXT_CHARS {
        out.push('…');
    }
    out
}

fn key_bytes(key: &str) -> Result<&'static [u8]> {
    match normalize_key_name(key).as_str() {
        "ctrl-c" => Ok(b"\x03"),
        "ctrl-d" => Ok(b"\x04"),
        "ctrl-z" => Ok(b"\x1a"),
        "ctrl-backslash" => Ok(b"\x1c"),
        "enter" => Ok(b"\n"),
        "tab" => Ok(b"\t"),
        "escape" => Ok(b"\x1b"),
        "backspace" => Ok(b"\x7f"),
        _ => bail!("unsupported terminal key: {key}"),
    }
}

fn normalize_key_name(key: &str) -> String {
    key.trim().to_ascii_lowercase().replace('_', "-")
}

fn tail_args(config: &PfsToolConfig, args: &Value) -> (u64, Option<usize>, Option<u64>) {
    let bytes = args
        .get("bytes")
        .and_then(Value::as_u64)
        .unwrap_or(config.default_tail_bytes)
        .min(config.max_tail_bytes);
    let lines = args
        .get("lines")
        .and_then(Value::as_u64)
        .map(|v| v as usize);
    let since_offset = args.get("since_offset").and_then(Value::as_u64);
    (bytes, lines, since_offset)
}

async fn pid_stdout_path(process_dir: &Path, pid: Pid) -> Result<PathBuf> {
    let pid = format_pid(pid);
    let candidates = [
        process_dir.join("running").join(&pid).join("stdout"),
        process_dir.join("history").join(&pid).join("stdout"),
        process_dir.join(&pid).join("stdout"),
    ];
    for path in candidates {
        if tokio::fs::try_exists(&path).await? {
            return Ok(path);
        }
    }
    bail!("stdout not found for pid {pid}");
}

async fn wait_and_tail(
    config: &PfsToolConfig,
    path: &Path,
    wait_ms: u64,
    args: &Value,
) -> Result<Value> {
    if wait_ms > 0 {
        tokio::time::sleep(Duration::from_millis(wait_ms)).await;
    }
    let (bytes, lines, since_offset) = tail_args(config, args);
    tail_file(config, path, bytes, lines, since_offset).await
}

async fn tail_file(
    config: &PfsToolConfig,
    path: &Path,
    bytes: u64,
    lines: Option<usize>,
    since_offset: Option<u64>,
) -> Result<Value> {
    let mut file = match tokio::fs::File::open(path).await {
        Ok(file) => file,
        Err(_) => {
            return Ok(json!({
                "content": "",
                "start_offset": 0,
                "end_offset": 0,
                "truncated": false,
            }));
        }
    };
    let len = file.metadata().await?.len();
    let start = since_offset
        .unwrap_or_else(|| len.saturating_sub(bytes))
        .min(len);
    file.seek(std::io::SeekFrom::Start(start)).await?;
    let read_limit = (len - start).min(config.max_tail_bytes);
    let mut buf = Vec::with_capacity(read_limit as usize);
    let n = timeout(
        Duration::from_secs(5),
        file.take(read_limit).read_to_end(&mut buf),
    )
    .await??;
    let mut content = String::from_utf8_lossy(&buf).to_string();
    if let Some(lines) = lines {
        let all = content.lines().collect::<Vec<_>>();
        let keep_from = all.len().saturating_sub(lines);
        content = all[keep_from..].join("\n");
    }
    Ok(json!({
        "content": content,
        "start_offset": start,
        "end_offset": start + n as u64,
        "total_bytes": len,
        "truncated": start > 0 || (len - start) > n as u64,
    }))
}

fn process_paths(workspace: &Path, proc_dir: &Path) -> Value {
    json!({
        "proc_dir": workspace_relative(workspace, proc_dir),
        "stdout": path_ref(workspace, &proc_dir.join("stdout")),
        "status": path_ref(workspace, &proc_dir.join("status")),
        "cmdline": path_ref(workspace, &proc_dir.join("cmdline")),
        "cwd": path_ref(workspace, &proc_dir.join("cwd")),
    })
}

fn workspace_relative(workspace: &Path, path: &Path) -> String {
    path_ref(workspace, path)
}

fn path_ref(workspace: &Path, path: &Path) -> String {
    path.strip_prefix(workspace).unwrap_or(path).as_posix_path()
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn tail_reads_end_of_large_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("stdout");
        tokio::fs::write(&path, "0123456789abcdef").await.unwrap();
        let out = tail_file(&PfsToolConfig::default(), &path, 4, None, None)
            .await
            .unwrap();
        assert_eq!(out["content"], "cdef");
        assert_eq!(out["truncated"], true);
    }

    #[tokio::test]
    async fn spawn_cwd_rejects_escape() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        let outside = tmp.path().join("outside");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        tokio::fs::create_dir_all(&outside).await.unwrap();
        let err = resolve_spawn_cwd(&workspace, Some(outside.to_str().unwrap()))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("escapes"));
    }

    #[tokio::test]
    async fn terminal_tool_description_discourages_shell_command_usage() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let runtime =
            PfsToolRuntime::create(workspace.clone(), workspace.join(".dolores/processes"))
                .await
                .unwrap();
        let tool = create_terminal_tool(runtime.clone(), None).unwrap();
        runtime.shutdown_graceful().await;

        assert!(
            tool.help
                .contains("Do not run `terminal` inside shell_command")
        );
        assert!(tool.help.contains("long-running background execution"));
        assert!(tool.help.contains("terminal-like processes"));
        assert!(tool.help.contains("development servers"));
        assert!(
            tool.input_schema["properties"]["exe"]["description"]
                .as_str()
                .unwrap_or("")
                .contains("cmd.exe")
        );
        assert!(
            tool.input_schema["properties"]["action"]["description"]
                .as_str()
                .unwrap_or("")
                .contains("not a shell command")
        );
        assert_eq!(tool.input_schema["properties"]["expect"]["type"], "string");
        assert_eq!(
            tool.input_schema["properties"]["expect_regex"]["type"],
            "string"
        );
        assert!(
            tool.input_schema["properties"]["action"]["enum"]
                .as_array()
                .unwrap()
                .contains(&json!("wait"))
        );
    }

    #[tokio::test]
    async fn terminal_tool_spawns_and_tails_process_output() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let runtime =
            PfsToolRuntime::create(workspace.clone(), workspace.join(".dolores/processes"))
                .await
                .unwrap();
        let tool = create_terminal_tool(runtime.clone(), None).unwrap();
        #[cfg(windows)]
        let spawn_args = json!({
            "action": "spawn",
            "exe": "cmd.exe",
            "args": ["/C", "echo hello-terminal"],
            "wait_ms": 1000
        });
        #[cfg(not(windows))]
        let spawn_args = json!({
            "action": "spawn",
            "exe": "sh",
            "args": ["-lc", "echo hello-terminal"],
            "wait_ms": 1000
        });
        let spawned = tool.run(spawn_args).await.unwrap();
        let pid = spawned["pid"].as_str().unwrap().to_string();
        let mut content = String::new();
        for _ in 0..10 {
            let tailed = tool
                .run(json!({"action": "tail", "pid": pid, "bytes": 8000}))
                .await
                .unwrap();
            content = tailed["tail"]["content"].as_str().unwrap_or("").to_string();
            if content.contains("hello-terminal") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        runtime.shutdown_graceful().await;
        assert!(
            content.contains("hello-terminal"),
            "tail content: {content:?}"
        );
    }

    #[tokio::test]
    async fn pfs_spawn_returns_early_when_process_exits() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let runtime =
            PfsToolRuntime::create(workspace.clone(), workspace.join(".dolores/processes"))
                .await
                .unwrap();
        let tool = create_terminal_tool(runtime.clone(), None).unwrap();
        #[cfg(windows)]
        let spawn_args = json!({
            "action": "spawn",
            "exe": "cmd.exe",
            "args": ["/C", "echo spawn-done"],
            "wait_ms": 5000
        });
        #[cfg(not(windows))]
        let spawn_args = json!({
            "action": "spawn",
            "exe": "sh",
            "args": ["-lc", "echo spawn-done"],
            "wait_ms": 5000
        });
        let started = tokio::time::Instant::now();
        let spawned = tool.run(spawn_args).await.unwrap();

        assert!(started.elapsed() < Duration::from_secs(4));
        assert_eq!(spawned["process_state"], "exited");
        assert_eq!(spawned["exit_code"], 0);
        assert!(
            spawned["tail"]["content"]
                .as_str()
                .unwrap_or("")
                .contains("spawn-done")
        );
        let proc_dir = workspace.join(spawned["proc_dir"].as_str().unwrap());
        assert!(
            proc_dir.is_dir(),
            "missing proc dir: {}",
            proc_dir.display()
        );
        let stdout = workspace.join(spawned["paths"]["stdout"].as_str().unwrap());
        assert!(stdout.is_file(), "missing stdout: {}", stdout.display());
        runtime.shutdown_graceful().await;
    }

    #[tokio::test]
    async fn pfs_send_waits_and_returns_tail() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let runtime =
            PfsToolRuntime::create(workspace.clone(), workspace.join(".dolores/processes"))
                .await
                .unwrap();
        let tool = create_terminal_tool(runtime.clone(), None).unwrap();
        #[cfg(windows)]
        let spawned = tool
            .run(json!({
                "action": "spawn",
                "exe": "cmd.exe",
                "wait_ms": 1000
            }))
            .await
            .unwrap();
        #[cfg(not(windows))]
        let spawned = tool
            .run(json!({
                "action": "spawn",
                "exe": "sh",
                "wait_ms": 1000
            }))
            .await
            .unwrap();
        let pid = spawned["pid"].as_str().unwrap().to_string();
        #[cfg(windows)]
        let sent = tool
            .run(json!({
                "action": "send",
                "pid": pid,
                "input": "echo hello-send\r\n",
                "wait_ms": 5000,
                "expect": "hello-send"
            }))
            .await
            .unwrap();
        #[cfg(not(windows))]
        let sent = tool
            .run(json!({
                "action": "send",
                "pid": pid,
                "input": "echo hello-send\n",
                "wait_ms": 5000,
                "expect": "hello-send"
            }))
            .await
            .unwrap();
        let content = sent["tail"]["content"].as_str().unwrap_or("");
        assert_eq!(sent["timed_out"], false);
        assert!(
            sent["expect"]["match_count"].as_u64().unwrap_or(0) > 0,
            "expect result: {:?}",
            sent["expect"]
        );
        assert!(sent["expect"]["first_match"]["start"].as_u64().is_some());
        assert!(sent["expect"]["last_match"]["end"].as_u64().is_some());
        runtime.shutdown_graceful().await;
        assert!(content.contains("hello-send"), "tail content: {content:?}");
    }

    #[tokio::test]
    async fn pfs_send_can_follow_input_with_key() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let runtime =
            PfsToolRuntime::create(workspace.clone(), workspace.join(".dolores/processes"))
                .await
                .unwrap();
        let tool = create_terminal_tool(runtime.clone(), None).unwrap();
        #[cfg(windows)]
        let spawned = tool
            .run(json!({
                "action": "spawn",
                "exe": "cmd.exe",
                "wait_ms": 1000
            }))
            .await
            .unwrap();
        #[cfg(not(windows))]
        let spawned = tool
            .run(json!({
                "action": "spawn",
                "exe": "sh",
                "wait_ms": 1000
            }))
            .await
            .unwrap();
        let pid = spawned["pid"].as_str().unwrap().to_string();
        let sent = tool
            .run(json!({
                "action": "send",
                "pid": pid,
                "input": "echo hello-send-key",
                "key": "enter",
                "wait_ms": 5000,
                "expect": "hello-send-key"
            }))
            .await
            .unwrap();
        let content = sent["tail"]["content"].as_str().unwrap_or("");

        runtime.shutdown_graceful().await;
        assert_eq!(sent["timed_out"], false);
        assert_eq!(sent["key"], "enter");
        assert!(
            sent["expect"]["match_count"].as_u64().unwrap_or(0) > 0,
            "expect result: {:?}",
            sent["expect"]
        );
        assert!(
            content.contains("hello-send-key"),
            "tail content: {content:?}"
        );
    }

    #[tokio::test]
    async fn pfs_wait_observes_new_output_without_input() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let runtime =
            PfsToolRuntime::create(workspace.clone(), workspace.join(".dolores/processes"))
                .await
                .unwrap();
        let tool = create_terminal_tool(runtime.clone(), None).unwrap();
        #[cfg(windows)]
        let spawned = tool
            .run(json!({
                "action": "spawn",
                "exe": "cmd.exe",
                "wait_ms": 1000
            }))
            .await
            .unwrap();
        #[cfg(not(windows))]
        let spawned = tool
            .run(json!({
                "action": "spawn",
                "exe": "sh",
                "wait_ms": 1000
            }))
            .await
            .unwrap();
        let pid = spawned["pid"].as_str().unwrap().to_string();
        #[cfg(windows)]
        let input = "ping -n 2 127.0.0.1 >nul & echo wait-ready\r\n";
        #[cfg(not(windows))]
        let input = "sleep 0.2; echo wait-ready\n";
        tool.run(json!({
            "action": "send",
            "pid": pid,
            "input": input,
            "wait_ms": 0
        }))
        .await
        .unwrap();

        let waited = tool
            .run(json!({
                "action": "wait",
                "pid": pid,
                "expect_regex": "wait-ready",
                "wait_ms": 5000
            }))
            .await
            .unwrap();

        assert_eq!(waited["action"], "wait");
        assert_eq!(waited["timed_out"], false);
        assert!(
            waited["expect"]["match_count"].as_u64().unwrap_or(0) > 0,
            "wait result: {waited:?}"
        );
        assert!(
            waited["tail"]["content"]
                .as_str()
                .unwrap_or("")
                .contains("wait-ready")
        );
        runtime.shutdown_graceful().await;
    }

    #[tokio::test]
    async fn pfs_wait_returns_early_when_process_exits() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let runtime =
            PfsToolRuntime::create(workspace.clone(), workspace.join(".dolores/processes"))
                .await
                .unwrap();
        let tool = create_terminal_tool(runtime.clone(), None).unwrap();
        #[cfg(windows)]
        let spawned = tool
            .run(json!({
                "action": "spawn",
                "exe": "cmd.exe",
                "args": ["/C", "ping -n 2 127.0.0.1 >nul"],
                "wait_ms": 0
            }))
            .await
            .unwrap();
        #[cfg(not(windows))]
        let spawned = tool
            .run(json!({
                "action": "spawn",
                "exe": "sh",
                "args": ["-lc", "sleep 0.2"],
                "wait_ms": 0
            }))
            .await
            .unwrap();
        let pid = spawned["pid"].as_str().unwrap().to_string();
        let started = tokio::time::Instant::now();
        let waited = tool
            .run(json!({
                "action": "wait",
                "pid": pid,
                "expect": "never-produced",
                "wait_ms": 5000
            }))
            .await
            .unwrap();

        assert!(started.elapsed() < Duration::from_secs(4));
        assert_eq!(waited["timed_out"], false);
        assert_eq!(waited["expect"]["match_count"], 0);
        assert_eq!(waited["process_state"], "exited");
        assert_eq!(waited["exit_code"], 0);
        runtime.shutdown_graceful().await;
    }

    #[tokio::test]
    async fn string_expect_is_case_sensitive_literal_text() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("stdout");
        tokio::fs::write(&path, "readyXvalue\nREADY.value$\nready.value$\n")
            .await
            .unwrap();
        let expect = parse_expect(Some(&json!("ready.value$")), None)
            .unwrap()
            .unwrap();
        let result = scan_expect(&path, 0, &expect).await.unwrap();

        assert_eq!(result.match_count, 1);
        assert_eq!(result.first_match.as_ref().unwrap().text, "ready.value$");
        assert_eq!(result.first_match, result.last_match);
    }

    #[tokio::test]
    async fn expect_scan_reports_first_and_last_match() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("stdout");
        tokio::fs::write(&path, "old\nready one\nnoise\nREADY two\n")
            .await
            .unwrap();
        let expect = parse_expect(None, Some(&json!("(?i)ready")))
            .unwrap()
            .unwrap();
        let result = scan_expect(&path, 4, &expect).await.unwrap();
        assert_eq!(result.start_offset, 4);
        assert_eq!(result.match_count, 2);
        assert_eq!(result.first_match.as_ref().unwrap().text, "ready");
        assert_eq!(result.first_match.as_ref().unwrap().start, 4);
        assert_eq!(result.last_match.as_ref().unwrap().text, "READY");
        assert_eq!(result.last_match.as_ref().unwrap().start, 20);
    }

    #[tokio::test]
    async fn expect_scan_matches_prompt_after_terminal_controls() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("stdout");
        tokio::fs::write(
            &path,
            "\u{1b}[?2004h(base) \u{1b}[32mubuntu\u{1b}[m:~$ \u{1b}]0;title\u{7}\u{1b}[?25h",
        )
        .await
        .unwrap();
        let expect = parse_expect(None, Some(&json!("\\$\\s*$")))
            .unwrap()
            .unwrap();
        let result = scan_expect(&path, 0, &expect).await.unwrap();
        assert_eq!(result.match_count, 1);
        assert_eq!(result.first_match.as_ref().unwrap().text, "$ ");
    }

    #[test]
    fn expect_and_expect_regex_are_mutually_exclusive() {
        let err = parse_expect(Some(&json!("ready")), Some(&json!("ready|done"))).unwrap_err();

        assert!(err.to_string().contains("mutually exclusive"));
    }

    #[test]
    fn empty_expect_disables_expect_matching() {
        let expect = parse_expect(Some(&json!("")), None).unwrap();

        assert!(expect.is_none());
    }

    #[tokio::test]
    async fn pfs_key_sends_ctrl_c_and_returns_tail() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let runtime =
            PfsToolRuntime::create(workspace.clone(), workspace.join(".dolores/processes"))
                .await
                .unwrap();
        let tool = create_terminal_tool(runtime.clone(), None).unwrap();
        #[cfg(windows)]
        let spawned = tool
            .run(json!({
                "action": "spawn",
                "exe": "cmd.exe",
                "wait_ms": 1000
            }))
            .await
            .unwrap();
        #[cfg(not(windows))]
        let spawned = tool
            .run(json!({
                "action": "spawn",
                "exe": "sh",
                "wait_ms": 1000
            }))
            .await
            .unwrap();
        let pid = spawned["pid"].as_str().unwrap().to_string();
        let keyed = tool
            .run(json!({
                "action": "key",
                "pid": pid,
                "key": "ctrl-c",
                "wait_ms": 500
            }))
            .await
            .unwrap();
        runtime.shutdown_graceful().await;
        assert_eq!(keyed["ok"], true);
        assert_eq!(keyed["action"], "key");
        assert_eq!(keyed["key"], "ctrl-c");
        assert!(keyed["tail"].is_object());
    }

    #[tokio::test]
    async fn shutdown_graceful_clears_active_processes() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let runtime =
            PfsToolRuntime::create(workspace.clone(), workspace.join(".dolores/processes"))
                .await
                .unwrap();
        let tool = create_terminal_tool(runtime.clone(), None).unwrap();
        #[cfg(windows)]
        let spawn_args = json!({
            "action": "spawn",
            "exe": "cmd.exe",
            "wait_ms": 500
        });
        #[cfg(not(windows))]
        let spawn_args = json!({
            "action": "spawn",
            "exe": "sh",
            "wait_ms": 500
        });
        let spawned = tool.run(spawn_args).await.unwrap();
        assert_eq!(spawned["ok"], true);
        assert_eq!(runtime.active_process_count().await, 1);
        runtime.shutdown_graceful().await;
        assert_eq!(runtime.active_process_count().await, 0);
        runtime.shutdown_graceful().await;
    }

    #[test]
    fn env_must_be_string_object() {
        let env = parse_env(Some(&json!({"A": "B"}))).unwrap();
        assert_eq!(env, vec![("A".into(), "B".into())]);
        assert!(parse_env(Some(&json!({"A": 1}))).is_err());
    }

    #[test]
    fn wait_ms_is_capped_at_300_seconds() {
        let config = PfsToolConfig::default();
        assert_eq!(wait_ms_arg(&config, &json!({})), 500);
        assert_eq!(wait_ms_arg(&config, &json!({"wait_ms": 120_000})), 120_000);
        assert_eq!(wait_ms_arg(&config, &json!({"wait_ms": 300_000})), 300_000);
        assert_eq!(wait_ms_arg(&config, &json!({"wait_ms": 450_000})), 300_000);
    }

    #[test]
    fn pfs_tool_config_overrides_limits() {
        let config = PfsToolConfig::from_value(Some(json!({
            "max_active_processes": 2,
            "default_tail_bytes": 16,
            "max_tail_bytes": 64,
            "default_wait_ms": 25,
            "max_wait_ms": 100,
        })))
        .unwrap();
        assert_eq!(wait_ms_arg(&config, &json!({})), 25);
        assert_eq!(wait_ms_arg(&config, &json!({"wait_ms": 500})), 100);
        assert_eq!(tail_args(&config, &json!({})).0, 16);
        assert_eq!(tail_args(&config, &json!({"bytes": 128})).0, 64);
    }

    #[test]
    fn pfs_tool_config_rejects_invalid_limits() {
        let err = PfsToolConfig::from_value(Some(json!({
            "default_tail_bytes": 65,
            "max_tail_bytes": 64,
        })))
        .unwrap_err();
        assert!(err.to_string().contains("default_tail_bytes"));
    }

    #[test]
    fn maps_terminal_key_names_to_control_bytes() {
        assert_eq!(key_bytes("ctrl-c").unwrap(), b"\x03");
        assert_eq!(key_bytes("CTRL_D").unwrap(), b"\x04");
        assert_eq!(key_bytes("enter").unwrap(), b"\n");
        assert!(key_bytes("ctrl-x").is_err());
    }
}
