use super::command::CommandMcpServer;
use super::legacy_sse::LegacySseTransport;
use super::resolver::{ResolvedMcpRuntime, ResolvedMcpServer};
use super::utils::{map_to_json_object, normalized_bearer_token};
use anyhow::{Context, bail};
use rmcp::model::{
    CallToolRequestParams, ListResourceTemplatesResult, ListResourcesResult,
    PaginatedRequestParams, ReadResourceRequestParams, ReadResourceResult,
};
use rmcp::service::RunningService;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::{StreamableHttpClientTransport, TokioChildProcess};
use rmcp::{RoleClient, ServiceExt};
use serde_json::Value;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

type McpRunningService = RunningService<RoleClient, ()>;

struct EmbeddedServerLease {
    shutdown: CancellationToken,
    command: CommandMcpServer,
    task: Option<JoinHandle<anyhow::Result<()>>>,
}

impl Drop for EmbeddedServerLease {
    fn drop(&mut self) {
        self.shutdown.cancel();
        let Some(mut task) = self.task.take() else {
            return;
        };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                if timeout(Duration::from_millis(250), &mut task)
                    .await
                    .is_err()
                {
                    task.abort();
                    let _ = task.await;
                }
            });
        } else {
            task.abort();
        }
    }
}

pub(crate) struct McpClient {
    name: String,
    tools_include: Vec<String>,
    tools_exclude: Vec<String>,
    request_timeout_ms: u64,
    service: Mutex<McpRunningService>,
    _embedded_server: Option<EmbeddedServerLease>,
}

impl McpClient {
    pub(super) async fn close(mut self) -> anyhow::Result<()> {
        self.service.into_inner().cancel().await?;
        if let Some(mut embedded) = self._embedded_server.take() {
            embedded.shutdown.cancel();
            if let Some(task) = embedded.task.take() {
                task.await??;
            }
        }
        Ok(())
    }

    pub(super) async fn connect(server: ResolvedMcpServer) -> anyhow::Result<Self> {
        match server.runtime.clone() {
            ResolvedMcpRuntime::Stdio {
                program,
                args,
                cwd,
                env,
            } => {
                let mut command = Command::new(&program);
                command
                    .args(args)
                    .current_dir(cwd)
                    .envs(env)
                    .kill_on_drop(true);
                #[cfg(windows)]
                {
                    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                    command.creation_flags(CREATE_NO_WINDOW);
                }
                let transport = TokioChildProcess::builder(command)
                    .stderr(Stdio::null())
                    .spawn()
                    .with_context(|| {
                        format!(
                            "failed to spawn MCP server {} using {}",
                            server.name,
                            program.display()
                        )
                    })?
                    .0;
                let service = timeout(
                    Duration::from_millis(server.connect_timeout_ms),
                    ().serve(transport),
                )
                .await
                .with_context(|| format!("MCP server {} connect timed out", server.name))?
                .with_context(|| format!("failed to initialize MCP server {}", server.name))?;
                Ok(Self::from_service(server, service, None))
            }
            ResolvedMcpRuntime::StreamableHttp {
                url,
                headers,
                bearer_token,
            } => {
                let mut config = StreamableHttpClientTransportConfig::with_uri(url.to_string())
                    .custom_headers(headers);
                if let Some(token) = normalized_bearer_token(bearer_token.as_deref()) {
                    config = config.auth_header(token);
                }
                let transport = StreamableHttpClientTransport::from_config(config);
                let service = timeout(
                    Duration::from_millis(server.connect_timeout_ms),
                    ().serve(transport),
                )
                .await
                .with_context(|| format!("MCP server {} connect timed out", server.name))?
                .with_context(|| format!("failed to initialize MCP server {}", server.name))?;
                Ok(Self::from_service(server, service, None))
            }
            ResolvedMcpRuntime::Sse {
                url,
                headers,
                bearer_token,
            } => {
                let service = timeout(Duration::from_millis(server.connect_timeout_ms), async {
                    let transport = LegacySseTransport::connect(
                        url,
                        headers,
                        normalized_bearer_token(bearer_token.as_deref()),
                        Duration::from_millis(server.request_timeout_ms),
                    )
                    .await?;
                    ().serve(transport)
                        .await
                        .context("HTTP+SSE initialization failed")
                })
                .await
                .with_context(|| format!("MCP server {} connect timed out", server.name))?
                .with_context(|| {
                    format!("failed to connect HTTP+SSE MCP server {}", server.name)
                })?;
                Ok(Self::from_service(server, service, None))
            }
            ResolvedMcpRuntime::Command(config) => {
                let (client_io, server_io) = tokio::io::duplex(64 * 1024);
                let shutdown = CancellationToken::new();
                let server_shutdown = shutdown.clone();
                let command_server = CommandMcpServer::new(server.name.clone(), config);
                let local_command = command_server.clone();
                let task = tokio::spawn(async move {
                    let running = command_server
                        .serve_with_ct(server_io, server_shutdown)
                        .await
                        .context("failed to start embedded command MCP server")?;
                    running
                        .waiting()
                        .await
                        .context("embedded command MCP server failed")?;
                    Ok(())
                });
                let service = match timeout(
                    Duration::from_millis(server.connect_timeout_ms),
                    ().serve(client_io),
                )
                .await
                {
                    Ok(Ok(service)) => service,
                    Ok(Err(error)) => {
                        shutdown.cancel();
                        task.abort();
                        let _ = task.await;
                        return Err(error).with_context(|| {
                            format!("failed to initialize command MCP server {}", server.name)
                        });
                    }
                    Err(error) => {
                        shutdown.cancel();
                        task.abort();
                        let _ = task.await;
                        return Err(error).with_context(|| {
                            format!("command MCP server {} connect timed out", server.name)
                        });
                    }
                };
                Ok(Self::from_service(
                    server,
                    service,
                    Some(EmbeddedServerLease {
                        shutdown,
                        command: local_command,
                        task: Some(task),
                    }),
                ))
            }
        }
    }

    fn from_service(
        server: ResolvedMcpServer,
        service: McpRunningService,
        embedded_server: Option<EmbeddedServerLease>,
    ) -> Self {
        Self {
            name: server.name,
            tools_include: server.tools_include,
            tools_exclude: server.tools_exclude,
            request_timeout_ms: server.request_timeout_ms,
            service: Mutex::new(service),
            _embedded_server: embedded_server,
        }
    }

    pub(super) async fn list_tools(&self) -> anyhow::Result<Vec<rmcp::model::Tool>> {
        let service = self.service.lock().await;
        timeout(
            Duration::from_millis(self.request_timeout_ms),
            service.peer().list_all_tools(),
        )
        .await
        .with_context(|| format!("MCP server {} tools/list timed out", self.name))?
        .with_context(|| format!("MCP server {} tools/list failed", self.name))
    }

    #[cfg(test)]
    pub(super) async fn call_tool(
        &self,
        name: &str,
        arguments: Value,
    ) -> anyhow::Result<rmcp::model::CallToolResult> {
        self.call_tool_cancelable(name, arguments, CancellationToken::new())
            .await
    }

    pub(super) async fn call_tool_cancelable(
        &self,
        name: &str,
        arguments: Value,
        cancellation: CancellationToken,
    ) -> anyhow::Result<rmcp::model::CallToolResult> {
        if let Some(embedded) = &self._embedded_server {
            return embedded
                .command
                .execute_local(name, arguments, cancellation)
                .await;
        }
        if cancellation.is_cancelled() {
            return Err(crate::tools::RuntimeError::Cancelled.into());
        }
        let params = match arguments {
            Value::Object(map) => {
                CallToolRequestParams::new(name.to_string()).with_arguments(map_to_json_object(map))
            }
            Value::Null => CallToolRequestParams::new(name.to_string()),
            other => bail!("MCP tool arguments must be an object, got {other}"),
        };
        let service = tokio::select! {
            _ = cancellation.cancelled() => return Err(crate::tools::RuntimeError::Cancelled.into()),
            service = self.service.lock() => service,
        };
        let peer = service.peer().clone();
        drop(service);
        if cancellation.is_cancelled() {
            return Err(crate::tools::RuntimeError::Cancelled.into());
        }
        let request =
            rmcp::model::ClientRequest::CallToolRequest(rmcp::model::CallToolRequest::new(params));
        let mut pending = timeout(
            Duration::from_millis(self.request_timeout_ms),
            peer.send_cancellable_request(request, rmcp::service::PeerRequestOptions::no_options()),
        )
        .await
        .map_err(|_| {
            crate::tools::RuntimeError::OutcomeUnknown(format!(
                "MCP {} request dispatch timed out",
                self.name
            ))
        })?
        .map_err(|error| {
            crate::tools::RuntimeError::OutcomeUnknown(format!(
                "MCP {} dispatch failed: {error}",
                self.name
            ))
        })?;
        let response = tokio::select! {
            _ = cancellation.cancelled() => None,
            result = timeout(Duration::from_millis(self.request_timeout_ms), &mut pending.rx) => result.ok(),
        };
        if let Some(response) = response {
            return match response {
                Ok(Ok(rmcp::model::ServerResult::CallToolResult(result))) => Ok(result),
                other => Err(crate::tools::RuntimeError::OutcomeUnknown(format!(
                    "MCP {} lost or rejected the final reply after dispatch: {other:?}",
                    self.name
                ))
                .into()),
            };
        }
        let id = pending.id.clone();
        let _ = timeout(
            Duration::from_secs(1),
            pending.cancel(Some("Dolores run cancelled or request expired".into())),
        )
        .await;
        // A sent cancellation isn't proof that a remote side effect stopped.
        Err(crate::tools::RuntimeError::OutcomeUnknown(format!(
            "MCP {} request {id} cancelled; remote outcome is unconfirmed",
            self.name
        ))
        .into())
    }

    pub(super) async fn supports_resources(&self) -> bool {
        let service = self.service.lock().await;
        service
            .peer()
            .peer_info()
            .is_some_and(|info| info.capabilities.resources.is_some())
    }

    pub(super) async fn list_resources(
        &self,
        cursor: Option<String>,
    ) -> anyhow::Result<ListResourcesResult> {
        let service = self.service.lock().await;
        let params = PaginatedRequestParams::default().with_cursor(cursor);
        timeout(
            Duration::from_millis(self.request_timeout_ms),
            service.peer().list_resources(Some(params)),
        )
        .await
        .with_context(|| format!("MCP server {} resources/list timed out", self.name))?
        .with_context(|| format!("MCP server {} resources/list failed", self.name))
    }

    pub(super) async fn list_resource_templates(
        &self,
        cursor: Option<String>,
    ) -> anyhow::Result<ListResourceTemplatesResult> {
        let service = self.service.lock().await;
        let params = PaginatedRequestParams::default().with_cursor(cursor);
        timeout(
            Duration::from_millis(self.request_timeout_ms),
            service.peer().list_resource_templates(Some(params)),
        )
        .await
        .with_context(|| {
            format!(
                "MCP server {} resources/templates/list timed out",
                self.name
            )
        })?
        .with_context(|| format!("MCP server {} resources/templates/list failed", self.name))
    }

    pub(super) async fn read_resource(&self, uri: &str) -> anyhow::Result<ReadResourceResult> {
        let service = self.service.lock().await;
        timeout(
            Duration::from_millis(self.request_timeout_ms),
            service
                .peer()
                .read_resource(ReadResourceRequestParams::new(uri)),
        )
        .await
        .with_context(|| format!("MCP server {} resources/read timed out", self.name))?
        .with_context(|| format!("MCP server {} resources/read failed", self.name))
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::model::{CommandInputAdapterCfg, CommandSubcommandCfg, OutputAdapterCfg};
    use crate::tools::mcp::resolver::ResolvedCommandServerCfg;
    use serde_json::json;
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;

    fn declared_tool(name: &str) -> CommandSubcommandCfg {
        CommandSubcommandCfg {
            name: name.into(),
            description: "Declared without process discovery".into(),
            readonly: true,
            command_path: Vec::new(),
            args: Vec::new(),
            input_schema: json!({"type": "object", "properties": {}}),
            input: CommandInputAdapterCfg::Arguments,
            output: OutputAdapterCfg::Raw,
            success_exit_codes: BTreeSet::from([0]),
            timeout_ms: None,
        }
    }

    #[tokio::test]
    async fn embedded_command_uses_duplex_and_lists_without_spawning_program() {
        let server = ResolvedMcpServer {
            name: "commands".into(),
            runtime: ResolvedMcpRuntime::Command(ResolvedCommandServerCfg {
                program: PathBuf::from("program-that-must-not-run"),
                base_args: Vec::new(),
                cwd: std::env::current_dir().unwrap(),
                env: BTreeMap::new(),
                default_timeout_ms: 1_000,
                tools: vec![declared_tool("declared")],
            }),
            tools_include: vec!["declared".into()],
            tools_exclude: vec!["declared".into()],
            request_timeout_ms: 2_000,
            connect_timeout_ms: 2_000,
        };
        let client = McpClient::connect(server).await.unwrap();
        let tools = client.list_tools().await.unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name.as_ref(), "declared");
        assert!(!client.allows_tool("declared"));
        assert!(!client.allows_tool("other"));
    }
}
