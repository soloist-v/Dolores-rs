use crate::config::{ConfigTemplateContext, McpConfig, render_config_template};
use crate::database::crud::data_home as data_home_crud;
use crate::database::model::{McpServerRecord, McpServerTransport};
use crate::tools::{ToolHandlerOutput, ToolInvocationContext, ToolSpec};
use anyhow::{Context, Result, anyhow, bail};
use http::{HeaderName, HeaderValue};
use rmcp::model::{CallToolRequestParams, JsonObject};
use rmcp::service::RunningService;
use rmcp::transport::{
    StreamableHttpClientTransport, TokioChildProcess,
    streamable_http_client::StreamableHttpClientTransportConfig,
};
use rmcp::{RoleClient, ServiceExt};
use serde_json::{Map, Value};
use sqlx::SqlitePool;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::env;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use tokio::process::Command;
use tokio::sync::Mutex;
use tokio::time::{Duration, timeout};

const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 60_000;
const DEFAULT_CALL_TIMEOUT_MS: u64 = 120_000;
const STARTUP_CONNECT_TIMEOUT_MS: u64 = 10_000;
const STARTUP_LIST_TOOLS_TIMEOUT_MS: u64 = 10_000;

type McpRunningService = RunningService<RoleClient, ()>;

struct McpManager {
    servers: BTreeMap<String, Arc<McpClient>>,
}

struct McpClient {
    name: String,
    tools_include: Vec<String>,
    tools_exclude: Vec<String>,
    timeout_ms: u64,
    service: Mutex<McpRunningService>,
}

#[derive(Clone)]
struct McpToolBinding {
    client: Arc<McpClient>,
    remote_tool_name: String,
}

pub async fn create_mcp_tools(
    pool: SqlitePool,
    config: &McpConfig,
    template_context: &ConfigTemplateContext,
) -> Result<Vec<ToolSpec>> {
    if config.servers.is_empty() {
        return Ok(Vec::new());
    }

    let mut servers = Vec::new();
    for name in &config.servers {
        match data_home_crud::get_mcp_server_by_name(&pool, name).await {
            Ok(Some(server)) => match render_server_templates(server, template_context) {
                Ok(server) => servers.push(server),
                Err(exc) => {
                    tracing::warn!(
                        "skipping MCP server {} template render: {exc:#}",
                        name.trim()
                    )
                }
            },
            Ok(None) => tracing::warn!("configured MCP server not found: {}", name.trim()),
            Err(exc) => tracing::warn!("failed to load MCP server {}: {exc:#}", name.trim()),
        }
    }
    let manager = McpManager::connect(servers).await?;
    manager.list_tools().await
}

impl McpManager {
    async fn connect(servers: Vec<McpServerRecord>) -> Result<Self> {
        let mut connected = BTreeMap::new();
        for server in servers.into_iter().filter(|server| server.enabled) {
            let server_name = server.name.clone();
            match McpClient::connect(server).await {
                Ok(client) => {
                    let client = Arc::new(client);
                    connected.insert(client.name.clone(), client);
                }
                Err(exc) => {
                    tracing::warn!("skipping MCP server {server_name}: {exc:#}");
                }
            }
        }
        Ok(Self { servers: connected })
    }

    async fn list_tools(&self) -> Result<Vec<ToolSpec>> {
        let mut tools = Vec::new();
        let mut used_names = BTreeSet::new();
        for client in self.servers.values() {
            let remote_tools = match client.list_tools().await {
                Ok(remote_tools) => remote_tools,
                Err(exc) => {
                    tracing::warn!("skipping MCP server {} tools: {exc:#}", client.name);
                    continue;
                }
            };
            for remote_tool in remote_tools {
                if !client.allows_tool(remote_tool.name.as_ref()) {
                    continue;
                }
                let name = unique_tool_name(
                    &mut used_names,
                    &format!(
                        "mcp_{}_{}",
                        sanitize_tool_name(&client.name),
                        sanitize_tool_name(remote_tool.name.as_ref())
                    ),
                );
                let description = remote_tool
                    .description
                    .as_ref()
                    .map(|value| value.as_ref().to_string())
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| {
                        format!(
                            "Call MCP tool {} on server {}.",
                            remote_tool.name, client.name
                        )
                    });
                let input_schema = Value::Object((*remote_tool.input_schema).clone());
                let binding = McpToolBinding {
                    client: Arc::clone(client),
                    remote_tool_name: remote_tool.name.as_ref().to_string(),
                };
                let mut tool = ToolSpec::new_with_context(
                    name,
                    description,
                    input_schema,
                    move |_context: ToolInvocationContext, arguments: Value| {
                        let binding = binding.clone();
                        async move { binding.call_tool(arguments).await }
                    },
                );
                if remote_tool
                    .annotations
                    .as_ref()
                    .and_then(|annotations| annotations.read_only_hint)
                    .unwrap_or(false)
                {
                    tool.is_readonly = true;
                }
                tools.push(tool);
            }
        }
        Ok(tools)
    }
}

impl McpToolBinding {
    async fn call_tool(&self, arguments: Value) -> Result<ToolHandlerOutput> {
        let result = self
            .client
            .call_tool(&self.remote_tool_name, arguments)
            .await?;
        Ok(ToolHandlerOutput::Json(serde_json::to_value(result)?))
    }
}

impl McpClient {
    async fn connect(server: McpServerRecord) -> Result<Self> {
        match server.transport {
            McpServerTransport::Stdio => Self::connect_stdio(server).await,
            McpServerTransport::StreamableHttp | McpServerTransport::Sse => {
                Self::connect_streamable_http(server).await
            }
            McpServerTransport::Unknown => {
                bail!(
                    "MCP server {} uses unsupported transport {}",
                    server.name,
                    server.transport.as_str()
                );
            }
        }
    }

    async fn connect_stdio(server: McpServerRecord) -> Result<Self> {
        let command = server
            .command
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| anyhow!("MCP stdio server {} requires command", server.name))?;
        let program = resolve_stdio_command(command);
        let mut cmd = Command::new(&program);
        cmd.args(&server.args);
        if let Some(cwd) = server
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            cmd.current_dir(cwd);
        }
        for (key, value) in env_object(&server.env)? {
            cmd.env(key, value);
        }
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let transport = TokioChildProcess::builder(cmd)
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| {
                format!(
                    "failed to spawn MCP server {} with command {} resolved to {}",
                    server.name,
                    command,
                    program.display()
                )
            })?
            .0;
        let connect_timeout_ms = server
            .connect_timeout_ms
            .unwrap_or(DEFAULT_CONNECT_TIMEOUT_MS)
            .min(STARTUP_CONNECT_TIMEOUT_MS);
        let service = timeout(
            Duration::from_millis(connect_timeout_ms),
            ().serve(transport),
        )
        .await
        .with_context(|| format!("MCP server {} connect timed out", server.name))?
        .with_context(|| format!("failed to initialize MCP server {}", server.name))?;
        Ok(Self {
            name: server.name,
            tools_include: server.tools_include,
            tools_exclude: server.tools_exclude,
            timeout_ms: server.timeout_ms.unwrap_or(DEFAULT_CALL_TIMEOUT_MS),
            service: Mutex::new(service),
        })
    }

    async fn connect_streamable_http(server: McpServerRecord) -> Result<Self> {
        let url = server
            .url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                anyhow!(
                    "MCP {} server {} requires url",
                    server.transport.as_str(),
                    server.name
                )
            })?;
        let headers = header_object(&server.headers)?;
        let mut transport_config =
            StreamableHttpClientTransportConfig::with_uri(url.to_string()).custom_headers(headers);
        if let Some(auth) = normalized_bearer_token(server.auth.as_deref()) {
            transport_config = transport_config.auth_header(auth);
        }
        let transport = StreamableHttpClientTransport::from_config(transport_config);
        let connect_timeout_ms = server
            .connect_timeout_ms
            .unwrap_or(DEFAULT_CONNECT_TIMEOUT_MS)
            .min(STARTUP_CONNECT_TIMEOUT_MS);
        let service = timeout(
            Duration::from_millis(connect_timeout_ms),
            ().serve(transport),
        )
        .await
        .with_context(|| format!("MCP server {} connect timed out", server.name))?
        .with_context(|| format!("failed to initialize MCP server {}", server.name))?;
        Ok(Self {
            name: server.name,
            tools_include: server.tools_include,
            tools_exclude: server.tools_exclude,
            timeout_ms: server.timeout_ms.unwrap_or(DEFAULT_CALL_TIMEOUT_MS),
            service: Mutex::new(service),
        })
    }

    async fn list_tools(&self) -> Result<Vec<rmcp::model::Tool>> {
        let service = self.service.lock().await;
        timeout(
            Duration::from_millis(self.timeout_ms.min(STARTUP_LIST_TOOLS_TIMEOUT_MS)),
            service.peer().list_all_tools(),
        )
        .await
        .with_context(|| format!("MCP server {} tools/list timed out", self.name))?
        .with_context(|| format!("MCP server {} tools/list failed", self.name))
    }

    async fn call_tool(&self, name: &str, arguments: Value) -> Result<rmcp::model::CallToolResult> {
        let params = match arguments {
            Value::Object(map) => {
                CallToolRequestParams::new(name.to_string()).with_arguments(map_to_json_object(map))
            }
            Value::Null => CallToolRequestParams::new(name.to_string()),
            other => bail!("MCP tool arguments must be an object, got {other}"),
        };
        let service = self.service.lock().await;
        timeout(
            Duration::from_millis(self.timeout_ms),
            service.peer().call_tool(params),
        )
        .await
        .with_context(|| format!("MCP server {} tool call timed out", self.name))?
        .with_context(|| format!("MCP server {} tool {} failed", self.name, name))
    }

    fn allows_tool(&self, name: &str) -> bool {
        if !self.tools_include.is_empty()
            && !self
                .tools_include
                .iter()
                .any(|included| included.trim() == name)
        {
            return false;
        }
        !self
            .tools_exclude
            .iter()
            .any(|excluded| excluded.trim() == name)
    }
}

fn env_object(value: &Value) -> Result<Vec<(String, String)>> {
    let Value::Object(map) = value else {
        bail!("MCP server env must be an object");
    };
    map.iter()
        .map(|(key, value)| {
            let value = value
                .as_str()
                .ok_or_else(|| anyhow!("MCP server env value for {key} must be a string"))?;
            Ok((key.clone(), value.to_string()))
        })
        .collect()
}

fn header_object(value: &Value) -> Result<HashMap<HeaderName, HeaderValue>> {
    let Value::Object(map) = value else {
        bail!("MCP server headers must be an object");
    };
    let mut headers = HashMap::new();
    for (key, value) in map {
        let header_name = key
            .parse::<HeaderName>()
            .with_context(|| format!("invalid MCP server header name {key}"))?;
        let header_value = value
            .as_str()
            .ok_or_else(|| anyhow!("MCP server header value for {key} must be a string"))?
            .parse::<HeaderValue>()
            .with_context(|| format!("invalid MCP server header value for {key}"))?;
        headers.insert(header_name, header_value);
    }
    Ok(headers)
}

fn normalized_bearer_token(value: Option<&str>) -> Option<String> {
    let value = value?.trim();
    if value.is_empty() {
        return None;
    }
    Some(
        value
            .strip_prefix("Bearer ")
            .or_else(|| value.strip_prefix("bearer "))
            .unwrap_or(value)
            .trim()
            .to_string(),
    )
}

fn map_to_json_object(map: Map<String, Value>) -> JsonObject {
    map.into_iter().collect()
}

fn render_server_templates(
    mut server: McpServerRecord,
    context: &ConfigTemplateContext,
) -> Result<McpServerRecord> {
    server.command = render_optional_template(server.command.as_deref(), context)
        .with_context(|| format!("MCP server {} command template failed", server.name))?;
    server.args = render_vec_templates(&server.args, context)
        .with_context(|| format!("MCP server {} args template failed", server.name))?;
    server.cwd = render_optional_template(server.cwd.as_deref(), context)
        .with_context(|| format!("MCP server {} cwd template failed", server.name))?;
    if server.transport == McpServerTransport::Stdio
        && server
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .is_none()
    {
        server.cwd = Some(render_config_template("${workspace}", context)?);
    }
    server.env = render_json_templates(&server.env, context)
        .with_context(|| format!("MCP server {} env template failed", server.name))?;
    server.url = render_optional_template(server.url.as_deref(), context)
        .with_context(|| format!("MCP server {} url template failed", server.name))?;
    server.headers = render_json_templates(&server.headers, context)
        .with_context(|| format!("MCP server {} headers template failed", server.name))?;
    server.auth = render_optional_template(server.auth.as_deref(), context)
        .with_context(|| format!("MCP server {} auth template failed", server.name))?;
    server.tools_include = render_vec_templates(&server.tools_include, context)
        .with_context(|| format!("MCP server {} include tools template failed", server.name))?;
    server.tools_exclude = render_vec_templates(&server.tools_exclude, context)
        .with_context(|| format!("MCP server {} exclude tools template failed", server.name))?;
    Ok(server)
}

fn render_optional_template(
    value: Option<&str>,
    context: &ConfigTemplateContext,
) -> Result<Option<String>> {
    value
        .map(|value| render_config_template(value, context))
        .transpose()
}

fn render_vec_templates(values: &[String], context: &ConfigTemplateContext) -> Result<Vec<String>> {
    values
        .iter()
        .map(|value| render_config_template(value, context))
        .collect()
}

fn render_json_templates(value: &Value, context: &ConfigTemplateContext) -> Result<Value> {
    match value {
        Value::String(text) => Ok(Value::String(render_config_template(text, context)?)),
        Value::Array(items) => Ok(Value::Array(
            items
                .iter()
                .map(|item| render_json_templates(item, context))
                .collect::<Result<Vec<_>>>()?,
        )),
        Value::Object(map) => Ok(Value::Object(
            map.iter()
                .map(|(key, value)| Ok((key.clone(), render_json_templates(value, context)?)))
                .collect::<Result<Map<String, Value>>>()?,
        )),
        other => Ok(other.clone()),
    }
}

fn resolve_stdio_command(command: &str) -> PathBuf {
    let path = PathBuf::from(command);
    if path.is_absolute() || has_path_separator(command) {
        return path;
    }
    find_command_on_path(command).unwrap_or(path)
}

fn find_command_on_path(command: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    let extensions = command_extensions(command);
    for dir in env::split_paths(&path) {
        for extension in &extensions {
            let candidate = dir.join(format!("{command}{extension}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(windows)]
fn command_extensions(command: &str) -> Vec<String> {
    if Path::new(command).extension().is_some() {
        return vec![String::new()];
    }
    env::var_os("PATHEXT")
        .map(|value| {
            env::split_paths(&value)
                .map(|path| path.to_string_lossy().to_string())
                .filter(|value| !value.trim().is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|values| !values.is_empty())
        .unwrap_or_else(|| {
            [".COM", ".EXE", ".BAT", ".CMD"]
                .into_iter()
                .map(str::to_string)
                .collect()
        })
}

#[cfg(not(windows))]
fn command_extensions(_command: &str) -> Vec<String> {
    vec![String::new()]
}

fn has_path_separator(value: &str) -> bool {
    value.contains('/') || value.contains('\\')
}

fn unique_tool_name(used_names: &mut BTreeSet<String>, base: &str) -> String {
    let base = if base.trim().is_empty() {
        "mcp_tool".to_string()
    } else {
        base.to_string()
    };
    if used_names.insert(base.clone()) {
        return base;
    }
    for index in 2.. {
        let candidate = format!("{base}_{index}");
        if used_names.insert(candidate.clone()) {
            return candidate;
        }
    }
    unreachable!()
}

fn sanitize_tool_name(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut last_was_underscore = false;
    for ch in value.chars() {
        let valid = ch.is_ascii_alphanumeric() || ch == '_';
        if valid {
            out.push(ch.to_ascii_lowercase());
            last_was_underscore = false;
        } else if !last_was_underscore {
            out.push('_');
            last_was_underscore = true;
        }
    }
    let out = out.trim_matches('_').to_string();
    if out.is_empty() {
        "tool".to_string()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::model::McpToolExposeMode;
    use serde_json::json;
    use std::path::PathBuf;

    #[test]
    fn bearer_auth_accepts_token_or_header_value() {
        assert_eq!(
            normalized_bearer_token(Some("Bearer abc123")),
            Some("abc123".to_string())
        );
        assert_eq!(
            normalized_bearer_token(Some("abc123")),
            Some("abc123".to_string())
        );
        assert_eq!(normalized_bearer_token(Some("   ")), None);
    }

    #[test]
    fn header_object_accepts_string_values() {
        let headers = header_object(&json!({
            "X-Test": "ok",
            "Authorization": "Bearer explicit"
        }))
        .unwrap();
        assert_eq!(
            headers
                .get(&HeaderName::from_static("x-test"))
                .and_then(|value| value.to_str().ok()),
            Some("ok")
        );
    }

    #[test]
    fn header_object_rejects_non_string_values() {
        let err = header_object(&json!({"X-Test": 1})).unwrap_err();
        assert!(err.to_string().contains("must be a string"));
    }

    #[test]
    fn renders_server_templates_from_runtime_context() {
        let context = ConfigTemplateContext {
            data_home: PathBuf::from("D:/data"),
            workspace: PathBuf::from("D:/work/lua-rs"),
            config_dir: PathBuf::from("D:/data"),
            exe_dir: PathBuf::from("D:/app"),
            session_id: "session-1".to_string(),
            session_dir: PathBuf::from("D:/data/sessions/session-1"),
            private_dir: PathBuf::from("D:/data/sessions/session-1/private"),
            process_dir: PathBuf::from("D:/data/sessions/session-1/processes"),
        };
        let server = McpServerRecord {
            id: "1".to_string(),
            name: "fs-test".to_string(),
            enabled: true,
            transport: McpServerTransport::Stdio,
            command: Some("npx".to_string()),
            args: vec![
                "-y".to_string(),
                "@modelcontextprotocol/server-filesystem".to_string(),
                "${workspace}".to_string(),
            ],
            cwd: Some("${workspace}".to_string()),
            env: json!({"SESSION": "${session_id}", "ROOT": "${workspace}"}),
            url: Some("http://localhost/${session_id}".to_string()),
            headers: json!({"X-Workspace": "${workspace}"}),
            auth: Some("${session_id}".to_string()),
            timeout_ms: None,
            connect_timeout_ms: None,
            tools_include: vec!["read_file".to_string()],
            tools_exclude: vec!["${session_id}".to_string()],
            expose: McpToolExposeMode::Direct,
            source: "user".to_string(),
            metadata: json!({}),
        };

        let rendered = render_server_templates(server, &context).unwrap();

        assert_eq!(rendered.args[2], "D:/work/lua-rs");
        assert_eq!(rendered.cwd.as_deref(), Some("D:/work/lua-rs"));
        assert_eq!(rendered.env["SESSION"], "session-1");
        assert_eq!(rendered.env["ROOT"], "D:/work/lua-rs");
        assert_eq!(rendered.url.as_deref(), Some("http://localhost/session-1"));
        assert_eq!(rendered.headers["X-Workspace"], "D:/work/lua-rs");
        assert_eq!(rendered.auth.as_deref(), Some("session-1"));
        assert_eq!(rendered.tools_exclude, vec!["session-1"]);
    }

    #[test]
    fn stdio_server_defaults_cwd_to_workspace() {
        let context = ConfigTemplateContext {
            data_home: PathBuf::from("D:/data"),
            workspace: PathBuf::from("D:/work/lua-rs"),
            config_dir: PathBuf::from("D:/data"),
            exe_dir: PathBuf::from("D:/app"),
            session_id: "session-1".to_string(),
            session_dir: PathBuf::from("D:/data/sessions/session-1"),
            private_dir: PathBuf::from("D:/data/sessions/session-1/private"),
            process_dir: PathBuf::from("D:/data/sessions/session-1/processes"),
        };
        let server = McpServerRecord {
            id: "1".to_string(),
            name: "fs-test".to_string(),
            enabled: true,
            transport: McpServerTransport::Stdio,
            command: Some("npx".to_string()),
            args: vec!["${workspace}".to_string()],
            cwd: None,
            env: json!({}),
            url: None,
            headers: json!({}),
            auth: None,
            timeout_ms: None,
            connect_timeout_ms: None,
            tools_include: Vec::new(),
            tools_exclude: Vec::new(),
            expose: McpToolExposeMode::Direct,
            source: "user".to_string(),
            metadata: json!({}),
        };

        let rendered = render_server_templates(server, &context).unwrap();

        assert_eq!(rendered.cwd.as_deref(), Some("D:/work/lua-rs"));
    }
}
