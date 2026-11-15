mod config;
mod expect;
mod key;
mod output;
mod runtime;
mod screen;
mod send;
mod spawn;
mod tail;
mod tool_impl;
mod utils;
mod wait;

use crate::tools::core::error::ToolError;
use crate::tools::resource::ResourceHandle;
use crate::tools::{Invocation, ToolOutput, ToolSchema};
use anyhow::Result;
use async_trait::async_trait;
pub use runtime::{PfsResource, PfsToolRuntime};
use serde_json::{Value, json};
pub const MAX_EXPECT_PATTERN_CHARS: usize = 4_096;
pub const NAME: &str = "terminal";
pub(crate) const TOOLSET: &str = "terminal";
pub(crate) const EMOJI: &str = "💻";

pub fn create_terminal_tool(runtime: ResourceHandle<PfsResource>) -> Result<crate::tools::Tool> {
    Ok((TerminalTool { runtime }).into_tool())
}

struct TerminalTool {
    runtime: ResourceHandle<PfsResource>,
}

impl TerminalTool {
    pub(crate) fn into_tool(self) -> crate::tools::Tool {
        let schema = { terminal_schema(&config::PfsToolConfig::default()) };
        let mut metadata = crate::tools::ToolMetadata::new(schema, TOOLSET);
        metadata.emoji = EMOJI;
        let resource = self.runtime.clone();
        crate::tools::Tool::client(metadata, self).with_resource(&resource)
    }
}

#[async_trait]
impl crate::tools::ToolExecutor for TerminalTool {
    async fn execute(&self, args: Value, ctx: &Invocation) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput::Json(
            tool_impl::run_pfs_action(ctx.resource(&self.runtime)?.clone(), args).await?,
        ))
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
            "enum": ["spawn", "send", "wait", "key", "tail", "screen", "status", "list", "stop", "resize"],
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
        "input": {"type": "string", "description": "Text to send to stdin. Required for action=send. send will optionally wait, then return the output selected by output. To submit a line, include a trailing newline in input or provide key=\"enter\"."},
        "expect": {"type": "string", "description": format!("For action=send or wait: wait for this case-sensitive literal text in new stdout, then return early. Use an empty string to wait without matching an expectation. Waiting also ends if the process exits. Max {} chars. Mutually exclusive with expect_regex.", MAX_EXPECT_PATTERN_CHARS)},
        "expect_regex": {"type": "string", "description": format!("For action=send or wait: wait for this regular expression in new stdout, then return early. Waiting also ends if the process exits. Max {} chars. Use inline flags such as (?i) for case-insensitive matching. Mutually exclusive with expect.", MAX_EXPECT_PATTERN_CHARS)},
        "key": {
            "type": "string",
            "enum": ["ctrl-c", "ctrl-d", "ctrl-z", "ctrl-backslash", "enter", "tab", "escape", "backspace"],
            "description": "Terminal key to send for action=key, or after input for action=send. Control keys are sent as PTY control bytes."
        },
        "bytes": {"type": "integer", "description": format!("Maximum bytes for action=tail or output=tail. Default {} bytes, max {} bytes.", cfg.default_tail_bytes, cfg.max_tail_bytes)},
        "lines": {"type": "integer", "description": "Return only the last N lines from a tail window or rendered screen."},
        "since_offset": {"type": "integer", "description": "Read raw stdout from this byte offset for action=tail or output=tail."},
        "output": {
            "type": "string",
            "enum": ["tail", "screen"],
            "default": "screen",
            "description": "Output attached to spawn, send, wait, or key. Defaults to screen, the rendered terminal viewport. Explicitly choose tail for raw stdout; bytes and since_offset require output=tail."
        },
        "signal": {"type": "integer", "description": "Optional stop signal on Unix."},
        "rows": {"type": "integer", "default": 24},
        "cols": {"type": "integer", "default": 80},
        "wait_ms": {"type": "integer", "description": format!("For action=spawn, send, wait, or key: maximum wait before returning the selected output. spawn returns early when the process exits; send and wait return early when an expectation matches or the process exits. Default {}ms, max {}ms.", cfg.default_wait_ms, cfg.max_wait_ms)}
    },
    "required": ["action"]
    });
    ToolSchema {
        name: NAME.to_string(),
        description: format!(
            "Manage session-scoped terminal-like processes that need interaction, long-running background execution, or persistence across tool calls. Use terminal to start cmd.exe, PowerShell/pwsh, bash/sh, SSH sessions, REPLs, development servers, build tasks, and log-producing services instead of blocking execute_script. Do not run `terminal` inside execute_script; call this tool directly with JSON such as {{\"action\":\"spawn\"}}, {{\"action\":\"spawn\",\"exe\":\"powershell.exe\"}}, or {{\"action\":\"spawn\",\"exe\":\"bash\"}}. When exe is omitted, spawn defaults to powershell.exe on Windows and bash on Unix. Use send to write input, optionally followed by key such as enter, wait to observe output without writing, tail to read raw stdout, and screen to read the rendered terminal viewport. spawn/send/wait/key return screen by default; explicitly choose output=tail for raw stdout and byte offsets. Other actions are status/list/stop/resize. Use rg_processes or read_file on returned paths for large raw output. Maximum active processes: {}.",
            cfg.max_active_processes
        ),
        parameters,
        strict: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_exposes_screen_and_output_without_render() {
        let schema = catalog_schema();
        let properties = schema
            .parameters
            .get("properties")
            .and_then(Value::as_object)
            .unwrap();
        let actions = properties["action"]["enum"].as_array().unwrap();
        assert!(actions.iter().any(|value| value == "screen"));
        assert_eq!(properties["output"]["enum"], json!(["tail", "screen"]));
        assert_eq!(properties["output"]["default"], "screen");
        assert!(!properties.contains_key("render"));
    }
}
