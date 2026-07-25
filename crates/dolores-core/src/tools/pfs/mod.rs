mod config;
mod expect;
mod key;
mod runtime;
mod send;
mod spawn;
mod tail;
mod tool_impl;
mod utils;
mod wait;

use crate::tools::core::error::ToolError;
use crate::tools::{ToolHandler, ToolHandlerOutput, ToolInvocationContext, ToolSchema};
use anyhow::Result;
use async_trait::async_trait;
pub use runtime::PfsToolRuntime;
use serde_json::{Value, json};
pub const MAX_EXPECT_PATTERN_CHARS: usize = 4_096;
pub const NAME: &str = "terminal";
pub(crate) const TOOLSET: &str = "terminal";
pub(crate) const EMOJI: &str = "💻";

pub fn create_terminal_tool(runtime: PfsToolRuntime) -> Result<Box<dyn ToolHandler>> {
    Ok(Box::new(TerminalTool { runtime }))
}

struct TerminalTool {
    runtime: PfsToolRuntime,
}

#[async_trait]
impl ToolHandler for TerminalTool {
    fn name(&self) -> &str {
        NAME
    }
    fn toolset(&self) -> &'static str {
        TOOLSET
    }
    fn schema(&self) -> ToolSchema {
        terminal_schema(self.runtime.config())
    }
    async fn execute(
        &self,
        args: Value,
        _ctx: &ToolInvocationContext,
    ) -> Result<ToolHandlerOutput, ToolError> {
        Ok(ToolHandlerOutput::Json(
            tool_impl::run_pfs_action(self.runtime.clone(), args).await?,
        ))
    }
    fn emoji(&self) -> &'static str {
        EMOJI
    }
}

pub(crate) fn catalog_schema() -> ToolSchema {
    terminal_schema(&config::PfsToolConfig::default())
}

fn terminal_schema(cfg: &config::PfsToolConfig) -> ToolSchema {
    let parameters = json!({
    "type": "object",
    "properties": {
        "action": {
            "type": "string",
            "enum": ["spawn", "send", "wait", "key", "tail", "status", "list", "stop", "resize"],
            "description": "Terminal session operation to perform. This is not a shell command."
        },
        "pid": {"type": "string", "description": "Terminal session pid returned by spawn."},
        "exe": {"type": "string", "description": "Executable to spawn. If omitted or empty, defaults to powershell.exe on Windows and bash on Unix. Examples include cmd.exe, powershell.exe, pwsh, bash, sh, ssh, python, or node."},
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
    ToolSchema {
        name: NAME.to_string(),
        description: format!(
            "Manage session-scoped terminal-like processes that need interaction, long-running background execution, or persistence across tool calls. Use terminal to start cmd.exe, PowerShell/pwsh, bash/sh, SSH sessions, REPLs, development servers, build tasks, and log-producing services instead of blocking shell_command. Do not run `terminal` inside shell_command; call this tool directly with JSON such as {{\"action\":\"spawn\"}}, {{\"action\":\"spawn\",\"exe\":\"powershell.exe\"}}, or {{\"action\":\"spawn\",\"exe\":\"bash\"}}. When exe is omitted, spawn defaults to powershell.exe on Windows and bash on Unix. Use send to write input, optionally followed by key such as enter, wait to observe new output without writing, and tail to read existing output immediately. Other actions are spawn/key/status/list/stop/resize. Use rg_processes or read_file on returned paths for large output. Maximum active processes: {}.",
            cfg.max_active_processes
        ),
        parameters,
        strict: None,
    }
}
