use super::binding::McpToolBinding;
use super::client::McpClient;
use super::resolver::resolve_server;
use crate::config::ConfigTemplateContext;
use crate::database::model::{AgentKind, InstalledMcpServer};
use crate::service::event::McpStateChangedEvent;
use crate::service::notify::ServiceNotification;
use crate::tools::core::error::ToolError;
use crate::tools::{
    SideEffect, ToolHandler, ToolHandlerOutput, ToolIcon, ToolIconTheme, ToolInvocationContext,
    ToolOrigin, ToolSchema,
};
use async_trait::async_trait;
use serde_json::Value;
use sqlx::SqlitePool;
use std::collections::BTreeSet;
use std::sync::Arc;

#[derive(Clone)]
pub struct McpManager {
    servers: Vec<InstalledMcpServer>,
    context: ConfigTemplateContext,
    pool: SqlitePool,
}

impl McpManager {
    pub fn new(
        servers: Vec<InstalledMcpServer>,
        context: ConfigTemplateContext,
        pool: SqlitePool,
    ) -> McpManager {
        Self {
            servers,
            context,
            pool,
        }
    }

    pub async fn fetch_tools(
        &self,
        session_id: &str,
        agent_kinds: Vec<AgentKind>,
    ) -> anyhow::Result<Vec<Box<dyn ToolHandler>>> {
        let mut tools = Vec::new();
        let mut used_names = BTreeSet::new();
        let agent_kinds = BTreeSet::from_iter(agent_kinds);
        for installed in self.servers.clone() {
            let registration = &installed.registration;
            let server_id = registration.id.clone();
            if registration
                .allowed_agent_kinds
                .intersection(&agent_kinds)
                .next()
                .is_none()
            {
                continue;
            }
            let server_name = installed.manifest.name.clone();
            let server = match resolve_server(&self.pool, &self.context, &installed).await {
                Ok(server) => server,
                Err(error) => {
                    tracing::warn!("skipping MCP server {server_name}: {error:#}");
                    continue;
                }
            };
            crate::service::notify::service_notify(ServiceNotification::mcp_state_changed(
                McpStateChangedEvent::Connecting {
                    session_id: session_id.to_string(),
                    name: server_name.clone(),
                },
            ));
            let client = match McpClient::connect(server).await {
                Ok(client) => Arc::new(client),
                Err(exc) => {
                    tracing::warn!("skipping MCP server {server_name}: {exc:#}");
                    crate::service::notify::service_notify(ServiceNotification::mcp_state_changed(
                        McpStateChangedEvent::ConnectError {
                            session_id: session_id.to_string(),
                            name: server_name.clone(),
                            error: exc.to_string(),
                        },
                    ));
                    continue;
                }
            };
            crate::service::notify::service_notify(ServiceNotification::mcp_state_changed(
                McpStateChangedEvent::Connected {
                    session_id: session_id.to_string(),
                    name: server_name.clone(),
                },
            ));
            crate::service::notify::service_notify(ServiceNotification::mcp_state_changed(
                McpStateChangedEvent::FetchingTools {
                    session_id: session_id.to_string(),
                    name: server_name.clone(),
                },
            ));
            let remote_tools = match client.list_tools().await {
                Ok(remote_tools) => remote_tools,
                Err(exc) => {
                    tracing::warn!("skipping MCP server {} tools: {exc:#}", client.name());
                    crate::service::notify::service_notify(ServiceNotification::mcp_state_changed(
                        McpStateChangedEvent::FetchToolsError {
                            session_id: session_id.to_string(),
                            name: server_name.clone(),
                            error: exc.to_string(),
                        },
                    ));
                    continue;
                }
            };
            crate::service::notify::service_notify(ServiceNotification::mcp_state_changed(
                McpStateChangedEvent::FetchedTools {
                    session_id: session_id.to_string(),
                    name: server_name.clone(),
                },
            ));
            for remote_tool in remote_tools {
                if !client.allows_tool(remote_tool.name.as_ref()) {
                    continue;
                }
                let name =
                    unique_mcp_tool_name(&mut used_names, &server_name, remote_tool.name.as_ref());
                let description = remote_tool
                    .description
                    .as_ref()
                    .map(|value| value.as_ref().to_string())
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| {
                        format!(
                            "Call MCP tool {} on server {}.",
                            remote_tool.name,
                            client.name()
                        )
                    });
                let input_schema = Value::Object((*remote_tool.input_schema).clone());
                let remote_tool_name = remote_tool.name.as_ref().to_string();
                let icons = convert_mcp_icons(remote_tool.icons.as_deref());
                let binding = McpToolBinding {
                    client: Arc::clone(&client),
                    remote_tool_name: remote_tool_name.clone(),
                };
                let is_readonly = remote_tool
                    .annotations
                    .as_ref()
                    .and_then(|annotations| annotations.read_only_hint)
                    .unwrap_or(false);
                tools.push(Box::new(McpTool {
                    name,
                    description,
                    input_schema,
                    binding,
                    is_readonly,
                    origin: ToolOrigin::Mcp {
                        server_id: server_id.clone(),
                        remote_tool_name,
                    },
                    icons,
                }) as Box<dyn ToolHandler>);
            }
        }
        Ok(tools)
    }

    pub fn installed_servers(&self) -> &[InstalledMcpServer] {
        &self.servers
    }

    pub fn allowed_server_ids(&self, agent_kind: AgentKind) -> BTreeSet<String> {
        self.servers
            .iter()
            .filter(|server| {
                server.registration.enabled
                    && server
                        .registration
                        .allowed_agent_kinds
                        .contains(&agent_kind)
            })
            .map(|server| server.registration.id.clone())
            .collect()
    }

    pub async fn discover_server(
        &self,
        session_id: &str,
        agent_kind: AgentKind,
        server_id: &str,
    ) -> anyhow::Result<DiscoveredMcpServer> {
        let installed = self
            .servers
            .iter()
            .find(|server| server.registration.id == server_id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("MCP server is not available: {server_id}"))?;
        if !installed.registration.enabled
            || !installed
                .registration
                .allowed_agent_kinds
                .contains(&agent_kind)
        {
            anyhow::bail!("MCP server is not allowed for this agent: {server_id}");
        }
        self.discover_installed_server(session_id, installed).await
    }

    pub async fn discover_server_for_catalog(
        &self,
        session_id: &str,
        server_id: &str,
    ) -> anyhow::Result<DiscoveredMcpServer> {
        let installed = self
            .servers
            .iter()
            .find(|server| server.registration.id == server_id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("MCP server is not available: {server_id}"))?;
        if !installed.registration.enabled {
            anyhow::bail!("MCP server is disabled: {server_id}");
        }
        self.discover_installed_server(session_id, installed).await
    }

    async fn discover_installed_server(
        &self,
        session_id: &str,
        installed: InstalledMcpServer,
    ) -> anyhow::Result<DiscoveredMcpServer> {
        let server_name = installed.manifest.name.clone();
        let server = resolve_server(&self.pool, &self.context, &installed).await?;
        crate::service::notify::service_notify(ServiceNotification::mcp_state_changed(
            McpStateChangedEvent::Connecting {
                session_id: session_id.to_string(),
                name: server_name.clone(),
            },
        ));
        let client = match McpClient::connect(server).await {
            Ok(client) => Arc::new(client),
            Err(error) => {
                crate::service::notify::service_notify(ServiceNotification::mcp_state_changed(
                    McpStateChangedEvent::ConnectError {
                        session_id: session_id.to_string(),
                        name: server_name,
                        error: error.to_string(),
                    },
                ));
                return Err(error);
            }
        };
        crate::service::notify::service_notify(ServiceNotification::mcp_state_changed(
            McpStateChangedEvent::Connected {
                session_id: session_id.to_string(),
                name: installed.manifest.name.clone(),
            },
        ));
        crate::service::notify::service_notify(ServiceNotification::mcp_state_changed(
            McpStateChangedEvent::FetchingTools {
                session_id: session_id.to_string(),
                name: installed.manifest.name.clone(),
            },
        ));
        let remote_tools = match client.list_tools().await {
            Ok(tools) => tools,
            Err(error) => {
                crate::service::notify::service_notify(ServiceNotification::mcp_state_changed(
                    McpStateChangedEvent::FetchToolsError {
                        session_id: session_id.to_string(),
                        name: installed.manifest.name.clone(),
                        error: error.to_string(),
                    },
                ));
                return Err(error);
            }
        };
        crate::service::notify::service_notify(ServiceNotification::mcp_state_changed(
            McpStateChangedEvent::FetchedTools {
                session_id: session_id.to_string(),
                name: installed.manifest.name.clone(),
            },
        ));

        let mut used_names = BTreeSet::new();
        let mut tools = Vec::new();
        for remote_tool in remote_tools {
            if !client.allows_tool(remote_tool.name.as_ref()) {
                continue;
            }
            let remote_name = remote_tool.name.as_ref().to_string();
            let name = unique_mcp_tool_name(&mut used_names, &server_name, &remote_name);
            let description = remote_tool
                .description
                .as_ref()
                .map(|value| value.as_ref().to_string())
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| {
                    format!("Call MCP tool {} on server {}.", remote_name, client.name())
                });
            let input_schema = Value::Object((*remote_tool.input_schema).clone());
            let annotations = serde_json::to_value(&remote_tool.annotations)?;
            let icons = convert_mcp_icons(remote_tool.icons.as_deref());
            let is_readonly = remote_tool
                .annotations
                .as_ref()
                .and_then(|annotations| annotations.read_only_hint)
                .unwrap_or(false);
            let handler = Arc::new(McpTool {
                name,
                description,
                input_schema,
                binding: McpToolBinding {
                    client: Arc::clone(&client),
                    remote_tool_name: remote_name.clone(),
                },
                is_readonly,
                origin: ToolOrigin::Mcp {
                    server_id: installed.registration.id.clone(),
                    remote_tool_name: remote_name.clone(),
                },
                icons,
            }) as Arc<dyn ToolHandler>;
            tools.push(DiscoveredMcpTool {
                remote_name,
                annotations,
                handler,
            });
        }
        Ok(DiscoveredMcpServer {
            installed,
            client,
            tools,
        })
    }
}

pub struct DiscoveredMcpTool {
    pub remote_name: String,
    pub annotations: Value,
    pub handler: Arc<dyn ToolHandler>,
}

pub struct DiscoveredMcpServer {
    pub installed: InstalledMcpServer,
    pub(crate) client: Arc<McpClient>,
    pub tools: Vec<DiscoveredMcpTool>,
}

fn convert_mcp_icons(icons: Option<&[rmcp::model::Icon]>) -> Vec<ToolIcon> {
    icons
        .unwrap_or_default()
        .iter()
        .map(|icon| ToolIcon {
            src: icon.src.clone(),
            mime_type: icon.mime_type.clone(),
            sizes: icon.sizes.clone(),
            theme: icon.theme.as_ref().and_then(|theme| match theme {
                rmcp::model::IconTheme::Light => Some(ToolIconTheme::Light),
                rmcp::model::IconTheme::Dark => Some(ToolIconTheme::Dark),
                _ => None,
            }),
        })
        .collect()
}

struct McpTool {
    name: String,
    description: String,
    input_schema: Value,
    binding: McpToolBinding,
    is_readonly: bool,
    origin: ToolOrigin,
    icons: Vec<ToolIcon>,
}

#[async_trait]
impl ToolHandler for McpTool {
    fn name(&self) -> &str {
        &self.name
    }
    fn toolset(&self) -> &'static str {
        "mcp"
    }
    fn origin(&self) -> ToolOrigin {
        self.origin.clone()
    }
    fn icons(&self) -> Option<&[ToolIcon]> {
        (!self.icons.is_empty()).then_some(self.icons.as_slice())
    }
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: self.name.clone(),
            description: self.description.clone(),
            parameters: self.input_schema.clone(),
            strict: None,
        }
    }
    async fn execute(
        &self,
        arguments: Value,
        _ctx: &ToolInvocationContext,
    ) -> Result<ToolHandlerOutput, ToolError> {
        Ok(self.binding.call_tool(arguments).await?)
    }
    fn parallel_safe(&self) -> bool {
        self.is_readonly
    }
    fn side_effect(&self) -> SideEffect {
        if self.is_readonly {
            SideEffect::Read
        } else {
            SideEffect::Network
        }
    }
    fn idempotent(&self) -> bool {
        self.is_readonly
    }
    fn emoji(&self) -> &'static str {
        "🔌"
    }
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

fn unique_mcp_tool_name(
    used_names: &mut BTreeSet<String>,
    server_name: &str,
    remote_name: &str,
) -> String {
    let base = mcp_tool_name(server_name, remote_name);
    if used_names.insert(base.to_string()) {
        return base;
    }
    let identity = format!("{server_name}\0{remote_name}");
    let hash = blake3::hash(identity.as_bytes()).to_hex();
    unique_tool_name(used_names, &format!("{base}_{}", &hash.as_str()[..8]))
}

fn mcp_tool_name(server_name: &str, remote_name: &str) -> String {
    format!(
        "mcp-{}-{}",
        sanitize_tool_name(server_name),
        sanitize_tool_name(remote_name)
    )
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

    #[test]
    fn builds_readable_namespaced_mcp_tool_name() {
        assert_eq!(
            mcp_tool_name("GitHub Enterprise", "Create Issue"),
            "mcp__github_enterprise__create_issue"
        );
    }

    #[test]
    fn adds_stable_suffix_when_sanitized_mcp_tool_names_collide() {
        let mut used_names = BTreeSet::new();
        assert_eq!(
            unique_mcp_tool_name(&mut used_names, "GitHub", "Create Issue"),
            "mcp__github__create_issue"
        );

        let duplicate = unique_mcp_tool_name(&mut used_names, "GitHub", "Create-Issue");
        assert!(duplicate.starts_with("mcp__github__create_issue_"));
        assert_ne!(duplicate, "mcp__github__create_issue");
    }

    #[test]
    fn converts_all_mcp_icon_presentation_fields() {
        let icons = vec![
            rmcp::model::Icon::new("https://example.com/dark.png")
                .with_mime_type("image/png")
                .with_sizes(vec!["32x32".into(), "64x64".into()])
                .with_theme(rmcp::model::IconTheme::Dark),
        ];

        assert_eq!(
            convert_mcp_icons(Some(&icons)),
            vec![ToolIcon {
                src: "https://example.com/dark.png".into(),
                mime_type: Some("image/png".into()),
                sizes: Some(vec!["32x32".into(), "64x64".into()]),
                theme: Some(ToolIconTheme::Dark),
            }]
        );
        assert!(convert_mcp_icons(None).is_empty());
    }
}
