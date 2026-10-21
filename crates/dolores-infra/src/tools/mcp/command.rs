use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use super::resolver::ResolvedCommandServerCfg;
use crate::database::model::{CommandInputAdapterCfg, CommandSubcommandCfg, OutputAdapterCfg};
use anyhow::{Context, anyhow, bail};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerInfo, Tool, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

const RAW_STDOUT_LIMIT: usize = 8_000;
const RAW_STDERR_LIMIT: usize = 4_000;
const ADAPTER_STDOUT_LIMIT: usize = 2_000_000;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug)]
pub struct CommandExecutor {
    program: PathBuf,
    base_args: Vec<String>,
    cwd: PathBuf,
    env: BTreeMap<String, String>,
    default_timeout_ms: u64,
}

impl CommandExecutor {
    pub fn new(config: &ResolvedCommandServerCfg) -> Self {
        Self {
            program: config.program.clone(),
            base_args: config.base_args.clone(),
            cwd: config.cwd.clone(),
            env: config.env.clone(),
            default_timeout_ms: config.default_timeout_ms,
        }
    }

    pub async fn execute(
        &self,
        tool: &CommandSubcommandCfg,
        arguments: Value,
        cancellation: CancellationToken,
    ) -> anyhow::Result<Value> {
        let mut args = self.base_args.clone();
        args.extend(tool.command_path.iter().cloned());
        args.extend(
            tool.args
                .iter()
                .map(|value| render_argument_template(value, &arguments))
                .collect::<anyhow::Result<Vec<_>>>()?,
        );

        let mut command = Command::new(&self.program);
        command
            .args(&args)
            .current_dir(&self.cwd)
            .envs(&self.env)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if tool.input == CommandInputAdapterCfg::JsonStdin {
            command.stdin(Stdio::piped());
        } else {
            command.stdin(Stdio::null());
        }
        #[cfg(windows)]
        command.creation_flags(CREATE_NO_WINDOW);

        let mut child = command.spawn().with_context(|| {
            format!(
                "failed to start command MCP program {}",
                self.program.display()
            )
        })?;
        if tool.input == CommandInputAdapterCfg::JsonStdin {
            let mut stdin = child
                .stdin
                .take()
                .ok_or_else(|| anyhow!("command MCP stdin pipe was unavailable"))?;
            let bytes = serde_json::to_vec(&arguments)?;
            stdin.write_all(&bytes).await?;
            stdin.shutdown().await?;
        }

        let timeout_ms = tool.timeout_ms.unwrap_or(self.default_timeout_ms);
        let output = tokio::select! {
            _ = cancellation.cancelled() => bail!("command MCP tool call was cancelled"),
            result = tokio::time::timeout(Duration::from_millis(timeout_ms), child.wait_with_output()) => {
                result
                    .with_context(|| format!("command MCP tool timed out after {timeout_ms} ms"))?
                    .context("failed to wait for command MCP process")?
            }
        };

        let exit_code = output.status.code().unwrap_or(-1);
        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        if !tool.success_exit_codes.contains(&exit_code) {
            let stderr = truncate(&stderr, RAW_STDERR_LIMIT).0;
            bail!("command exited with code {exit_code}: {stderr}");
        }
        let raw = json!({
            "program": self.program.to_string_lossy(),
            "args": args,
            "cwd": self.cwd.to_string_lossy(),
            "returncode": exit_code,
            "stdout": truncate(&stdout, ADAPTER_STDOUT_LIMIT).0,
            "stderr": stderr,
            "stdout_truncated": stdout.len() > ADAPTER_STDOUT_LIMIT,
        });
        adapt_output(tool.output, raw)
    }
}

#[derive(Clone, Debug)]
pub struct CommandMcpServer {
    name: String,
    tools: Arc<Vec<CommandSubcommandCfg>>,
    executor: CommandExecutor,
}

impl CommandMcpServer {
    pub fn new(name: String, config: ResolvedCommandServerCfg) -> Self {
        let executor = CommandExecutor::new(&config);
        Self {
            name,
            tools: Arc::new(config.tools),
            executor,
        }
    }

    fn tool_definition(tool: &CommandSubcommandCfg) -> Tool {
        let schema = tool
            .input_schema
            .as_object()
            .expect("validated command tool schema")
            .clone();
        Tool::new(tool.name.clone(), tool.description.clone(), schema)
            .with_annotations(ToolAnnotations::new().read_only(tool.readonly))
    }
}

impl ServerHandler for CommandMcpServer {
    fn get_info(&self) -> ServerInfo {
        let _ = &self.name;
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build())
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.tools
            .iter()
            .find(|tool| tool.name == name)
            .map(Self::tool_definition)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult::with_all_items(
            self.tools.iter().map(Self::tool_definition).collect(),
        ))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let Some(tool) = self.tools.iter().find(|tool| tool.name == request.name) else {
            return Err(McpError::invalid_params(
                format!("unknown command MCP tool {}", request.name),
                None,
            ));
        };
        let arguments = Value::Object(request.arguments.unwrap_or_default().into_iter().collect());
        match self.executor.execute(tool, arguments, context.ct).await {
            Ok(value) => Ok(CallToolResult::structured(value).into()),
            Err(error) => {
                Ok(CallToolResult::error(vec![ContentBlock::text(format!("{error:#}"))]).into())
            }
        }
    }
}

fn render_argument_template(template: &str, arguments: &Value) -> anyhow::Result<String> {
    let mut rendered = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("${arg.") {
        rendered.push_str(&rest[..start]);
        let after = &rest[start + "${arg.".len()..];
        let end = after
            .find('}')
            .ok_or_else(|| anyhow!("unterminated argument placeholder in {template:?}"))?;
        let expression = &after[..end];
        let (name, default) = expression
            .split_once(":-")
            .map_or((expression, None), |(name, default)| (name, Some(default)));
        let value = arguments.get(name);
        if is_empty(value) {
            if let Some(default) = default {
                rendered.push_str(default);
            } else {
                bail!("missing required command argument: {name}");
            }
        } else {
            rendered.push_str(&value_to_string(value.expect("checked nonempty")));
        }
        rest = &after[end + 1..];
    }
    rendered.push_str(rest);
    Ok(rendered)
}

fn adapt_output(adapter: OutputAdapterCfg, raw: Value) -> anyhow::Result<Value> {
    match adapter {
        OutputAdapterCfg::Raw => {
            let (stdout, stdout_truncated) = truncate(
                raw.get("stdout").and_then(Value::as_str).unwrap_or(""),
                RAW_STDOUT_LIMIT,
            );
            let (stderr, stderr_truncated) = truncate(
                raw.get("stderr").and_then(Value::as_str).unwrap_or(""),
                RAW_STDERR_LIMIT,
            );
            Ok(json!({
                "program": raw["program"],
                "args": raw["args"],
                "cwd": raw["cwd"],
                "returncode": raw["returncode"],
                "stdout": stdout,
                "stderr": stderr,
                "stdout_truncated": raw.get("stdout_truncated").and_then(Value::as_bool).unwrap_or(false) || stdout_truncated,
                "stderr_truncated": stderr_truncated,
            }))
        }
        OutputAdapterCfg::Json => {
            let stdout = raw.get("stdout").and_then(Value::as_str).unwrap_or("");
            serde_json::from_str(stdout).context("command stdout did not contain valid JSON")
        }
        OutputAdapterCfg::JsonLines => {
            let stdout = raw.get("stdout").and_then(Value::as_str).unwrap_or("");
            stdout
                .lines()
                .filter(|line| !line.trim().is_empty())
                .enumerate()
                .map(|(index, line)| {
                    serde_json::from_str(line.trim()).with_context(|| {
                        format!("command stdout line {} is not valid JSON", index + 1)
                    })
                })
                .collect::<anyhow::Result<Vec<Value>>>()
                .map(Value::Array)
        }
    }
}

fn is_empty(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(value)) => value.is_empty(),
        _ => false,
    }
}

fn value_to_string(value: &Value) -> String {
    match value {
        Value::String(value) => value.clone(),
        Value::Number(value) => value.to_string(),
        Value::Bool(value) => value.to_string(),
        other => serde_json::to_string(other).unwrap_or_else(|_| other.to_string()),
    }
}

fn truncate(value: &str, max_chars: usize) -> (String, bool) {
    if value.chars().count() <= max_chars {
        (value.to_string(), false)
    } else {
        let mut value = value.chars().take(max_chars).collect::<String>();
        value.push_str("\n... (truncated)");
        (value, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn ripgrep_program() -> PathBuf {
        std::env::var_os("RIPGREP_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("rg"))
    }

    fn ripgrep_tool() -> CommandSubcommandCfg {
        CommandSubcommandCfg {
            name: "search".into(),
            description: "Search with ripgrep JSON output".into(),
            readonly: true,
            command_path: Vec::new(),
            args: vec![
                "--json".into(),
                "${arg.pattern}".into(),
                "${arg.path:-.}".into(),
            ],
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string"},
                    "path": {"type": "string"}
                },
                "required": ["pattern"]
            }),
            input: CommandInputAdapterCfg::Arguments,
            output: OutputAdapterCfg::JsonLines,
            success_exit_codes: BTreeSet::from([0, 1]),
            timeout_ms: None,
        }
    }

    #[test]
    fn argument_templates_support_defaults() {
        let arguments = json!({"pattern": "needle"});
        assert_eq!(
            render_argument_template("${arg.pattern}", &arguments).unwrap(),
            "needle"
        );
        assert_eq!(
            render_argument_template("${arg.path:-.}", &arguments).unwrap(),
            "."
        );
    }

    #[test]
    fn json_lines_adapter_returns_an_array() {
        let raw = json!({"stdout": "{\"type\":\"begin\"}\n{\"type\":\"end\"}\n"});
        let value = adapt_output(OutputAdapterCfg::JsonLines, raw).unwrap();
        assert_eq!(value.as_array().unwrap().len(), 2);
    }

    #[test]
    fn list_tools_is_manifest_only() {
        let server = CommandMcpServer::new(
            "test".into(),
            ResolvedCommandServerCfg {
                program: PathBuf::from("program-that-must-not-run"),
                base_args: Vec::new(),
                cwd: PathBuf::from("."),
                env: BTreeMap::new(),
                default_timeout_ms: 1_000,
                tools: vec![CommandSubcommandCfg {
                    name: "declared".into(),
                    description: "declared tool".into(),
                    readonly: true,
                    command_path: Vec::new(),
                    args: Vec::new(),
                    input_schema: json!({"type": "object"}),
                    input: CommandInputAdapterCfg::Arguments,
                    output: OutputAdapterCfg::Raw,
                    success_exit_codes: BTreeSet::from([0]),
                    timeout_ms: None,
                }],
            },
        );
        assert!(server.get_tool("declared").is_some());
    }

    #[tokio::test]
    async fn ripgrep_command_adapter_handles_matches_no_matches_and_errors() {
        let temp = tempfile::tempdir().unwrap();
        tokio::fs::write(temp.path().join("fixture.txt"), "needle\nother\n")
            .await
            .unwrap();
        let executor = CommandExecutor::new(&ResolvedCommandServerCfg {
            program: ripgrep_program(),
            base_args: Vec::new(),
            cwd: temp.path().to_path_buf(),
            env: BTreeMap::new(),
            default_timeout_ms: 10_000,
            tools: Vec::new(),
        });
        let tool = ripgrep_tool();

        let matches = executor
            .execute(
                &tool,
                json!({"pattern": "needle"}),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(matches.as_array().is_some_and(|items| !items.is_empty()));

        let no_matches = executor
            .execute(
                &tool,
                json!({"pattern": "absent"}),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let no_matches = no_matches.as_array().unwrap();
        assert!(!no_matches.is_empty());
        assert!(no_matches.iter().all(|event| event["type"] != "match"));

        let error = executor
            .execute(&tool, json!({"pattern": "["}), CancellationToken::new())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("code 2"), "{error:#}");
    }

    #[tokio::test]
    async fn json_stdin_adapter_writes_and_parses_the_arguments_object() {
        #[cfg(windows)]
        let (program, base_args) = (
            PathBuf::from("powershell.exe"),
            vec![
                "-NoProfile".into(),
                "-NonInteractive".into(),
                "-Command".into(),
                "[Console]::In.ReadToEnd()".into(),
            ],
        );
        #[cfg(not(windows))]
        let (program, base_args) = (PathBuf::from("sh"), vec!["-c".into(), "cat".into()]);

        let executor = CommandExecutor::new(&ResolvedCommandServerCfg {
            program,
            base_args,
            cwd: std::env::current_dir().unwrap(),
            env: BTreeMap::new(),
            default_timeout_ms: 10_000,
            tools: Vec::new(),
        });
        let tool = CommandSubcommandCfg {
            name: "stdin".into(),
            description: "Echo JSON stdin".into(),
            readonly: true,
            command_path: Vec::new(),
            args: Vec::new(),
            input_schema: json!({"type": "object"}),
            input: CommandInputAdapterCfg::JsonStdin,
            output: OutputAdapterCfg::Json,
            success_exit_codes: BTreeSet::from([0]),
            timeout_ms: None,
        };
        let arguments = json!({"query": "needle", "limit": 3});
        let output = executor
            .execute(&tool, arguments.clone(), CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(output, arguments);
    }
}
