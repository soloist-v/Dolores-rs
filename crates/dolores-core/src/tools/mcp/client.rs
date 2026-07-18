use super::utils::{
    env_object, header_object, map_to_json_object, normalized_bearer_token, resolve_stdio_command,
};
use crate::database::model::{McpServerData, McpServerTransport};

use anyhow::{Context, anyhow, bail};
use rmcp::model::CallToolRequestParams;
use rmcp::service::RunningService;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::{StreamableHttpClientTransport, TokioChildProcess};
use rmcp::{RoleClient, ServiceExt};
use serde_json::Value;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::Mutex;
use tokio::time::timeout;
const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 60_000;
const DEFAULT_CALL_TIMEOUT_MS: u64 = 120_000;
const STARTUP_CONNECT_TIMEOUT_MS: u64 = 10_000;
const STARTUP_LIST_TOOLS_TIMEOUT_MS: u64 = 10_000;

type McpRunningService = RunningService<RoleClient, ()>;

pub(super) struct McpClient {
    name: String,
    tools_include: Vec<String>,
    tools_exclude: Vec<String>,
    timeout_ms: u64,
    service: Mutex<McpRunningService>,
    server_data: McpServerData,
}

impl McpClient {
    pub(super) fn name(&self) -> &str {
        self.name.as_str()
    }
}

impl McpClient {
    pub(super) async fn connect(server: McpServerData) -> anyhow::Result<Self> {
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

    pub(super) async fn connect_stdio(server: McpServerData) -> anyhow::Result<Self> {
        let server_dup = server.clone();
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
            server_data: server_dup,
        })
    }

    pub(super) async fn connect_streamable_http(server: McpServerData) -> anyhow::Result<Self> {
        let server_dup = server.clone();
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
            server_data: server_dup,
        })
    }

    pub(super) async fn list_tools(&self) -> anyhow::Result<Vec<rmcp::model::Tool>> {
        let service = self.service.lock().await;
        timeout(
            Duration::from_millis(self.timeout_ms.min(STARTUP_LIST_TOOLS_TIMEOUT_MS)),
            service.peer().list_all_tools(),
        )
        .await
        .with_context(|| format!("MCP server {} tools/list timed out", self.name))?
        .with_context(|| format!("MCP server {} tools/list failed", self.name))
    }

    pub(super) async fn call_tool(
        &self,
        name: &str,
        arguments: Value,
    ) -> anyhow::Result<rmcp::model::CallToolResult> {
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

    pub(super) fn allows_tool(&self, name: &str) -> bool {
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

    pub fn server_data(&self) -> &McpServerData {
        &self.server_data
    }
}
