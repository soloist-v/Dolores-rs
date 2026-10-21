use super::{client::McpClient, resolver::resolve_server};
use crate::{
    config::ConfigTemplateContext,
    database::model::{AgentKind, InstalledMcpServer},
    tools::{
        Invocation, SideEffect, Tool, ToolExecutor, ToolIcon, ToolIconTheme, ToolMetadata,
        ToolOrigin, ToolOutput, ToolSchema,
        resource::{ResourceHandle, ResourceSpec, ShutdownContext, StartContext},
    },
};
use async_trait::async_trait;
use serde_json::Value;
use sqlx::SqlitePool;
use std::{collections::BTreeSet, sync::Arc};

#[derive(Clone)]
pub struct McpManager {
    servers: Vec<InstalledMcpServer>,
    context: ConfigTemplateContext,
    pool: SqlitePool,
    probe_scope: Option<Arc<crate::tools::Scope>>,
}

pub(crate) struct McpConnectionSpec {
    installed: InstalledMcpServer,
    context: ConfigTemplateContext,
    pool: SqlitePool,
}
#[async_trait]
impl ResourceSpec for McpConnectionSpec {
    type State = McpClient;
    async fn start(&self, _: &StartContext) -> anyhow::Result<McpClient> {
        let resolved = resolve_server(&self.pool, &self.context, &self.installed).await?;
        McpClient::connect(resolved).await
    }
    async fn close(&self, state: McpClient, _: &ShutdownContext) -> anyhow::Result<()> {
        state.close().await
    }
}
impl McpManager {
    pub fn new(
        servers: Vec<InstalledMcpServer>,
        context: ConfigTemplateContext,
        pool: SqlitePool,
    ) -> Self {
        Self {
            servers,
            context,
            pool,
            probe_scope: None,
        }
    }
    pub fn with_probe_scope(mut self, scope: Arc<crate::tools::Scope>) -> Self {
        self.probe_scope = Some(scope);
        self
    }
    pub fn installed_servers(&self) -> &[InstalledMcpServer] {
        &self.servers
    }
    pub fn allowed_server_ids(&self, kind: AgentKind) -> BTreeSet<String> {
        self.servers
            .iter()
            .filter(|server| {
                server.registration.enabled
                    && server.registration.allowed_agent_kinds.contains(&kind)
            })
            .map(|server| server.registration.id.clone())
            .collect()
    }
    pub(crate) fn connection(
        &self,
        server_id: &str,
    ) -> anyhow::Result<ResourceHandle<McpConnectionSpec>> {
        self.connection_with_id(server_id, format!("mcp:{server_id}"))
    }
    fn connection_with_id(
        &self,
        server_id: &str,
        resource_id: String,
    ) -> anyhow::Result<ResourceHandle<McpConnectionSpec>> {
        let installed = self
            .servers
            .iter()
            .find(|server| server.registration.id == server_id && server.registration.enabled)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("MCP server unavailable: {server_id}"))?;
        Ok(ResourceHandle::new(
            resource_id,
            McpConnectionSpec {
                installed,
                context: self.context.clone(),
                pool: self.pool.clone(),
            },
        ))
    }
    pub async fn discover_server(
        &self,
        _session: &str,
        kind: AgentKind,
        id: &str,
    ) -> anyhow::Result<DiscoveredMcpServer> {
        if !self.allowed_server_ids(kind).contains(id) {
            anyhow::bail!("MCP server not allowed: {id}");
        }
        self.probe(id).await
    }
    pub async fn discover_server_for_catalog(
        &self,
        _session: &str,
        id: &str,
    ) -> anyhow::Result<DiscoveredMcpServer> {
        self.probe(id).await
    }
    async fn probe(&self, id: &str) -> anyhow::Result<DiscoveredMcpServer> {
        let (scope, owner) = match &self.probe_scope {
            Some(scope) => (scope.clone(), None),
            None => {
                let (scope, owner) = crate::tools::Scope::service("mcp-probe");
                (scope, Some(owner))
            }
        };
        let handle = self.connection_with_id(id, format!("mcp-probe:{}", uuid::Uuid::now_v7()))?;
        scope.domain.register_resource(handle.managed())?;
        let call = Invocation {
            invocation_id: uuid::Uuid::now_v7().to_string(),
            request_id: String::new(),
            agent_id: scope.id.clone(),
            run_id: String::new(),
            tool_call_id: String::new(),
            tool_name: "mcp_probe".into(),
            workspace_root: self.context.workspace.clone(),
            private_dir: crate::storage::PrivateDir::new(self.context.session_dir.clone()),
            scope: scope.clone(),
            binding: None,
            leases: Arc::new(vec![]),
            stop_requested: None,
        };
        let ticket = scope.domain.admit(&call)?;
        let manager = self.clone();
        let id = id.to_owned();
        // The probe owns cleanup even when a catalog refresh drops its waiter.
        tokio::spawn(async move {
            use futures_util::FutureExt;
            let result = std::panic::AssertUnwindSafe(async {
                let _io = scope.domain.io.clone().acquire_owned().await?;
                scope.domain.begin(&ticket, &call)?;
                manager.discover_handle(&id, handle.clone()).await
            })
            .catch_unwind()
            .await;
            let closed = handle
                .managed()
                .close(tokio::time::Instant::now() + std::time::Duration::from_secs(5))
                .await;
            scope.domain.forget_closed_resource(handle.id());
            drop(ticket);
            if let Some(owner) = owner {
                owner
                    .shutdown(tokio::time::Instant::now() + std::time::Duration::from_secs(5))
                    .await;
            }
            closed?;
            match result {
                Ok(result) => result,
                Err(_) => anyhow::bail!("MCP probe panicked"),
            }
        })
        .await?
    }

    pub(crate) async fn discover_handle(
        &self,
        server_id: &str,
        connection: ResourceHandle<McpConnectionSpec>,
    ) -> anyhow::Result<DiscoveredMcpServer> {
        let installed = self
            .servers
            .iter()
            .find(|server| server.registration.id == server_id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("MCP server unavailable: {server_id}"))?;
        let client = connection.lease().await?;
        let remote_tools = client.list_tools().await?;
        let mut used_names = BTreeSet::new();
        let mut tools = Vec::new();
        for remote in remote_tools {
            if !client.allows_tool(remote.name.as_ref()) {
                continue;
            }
            let remote_name = remote.name.to_string();
            let name =
                unique_mcp_tool_name(&mut used_names, &installed.manifest.name, &remote_name);
            let description = remote
                .description
                .as_deref()
                .filter(|text| !text.trim().is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Call {remote_name} on {}.", installed.manifest.name));
            let annotations = serde_json::to_value(&remote.annotations)?;
            let readonly = remote
                .annotations
                .as_ref()
                .and_then(|value| value.read_only_hint)
                .unwrap_or(false);
            let schema = ToolSchema {
                name,
                description,
                parameters: Value::Object((*remote.input_schema).clone()),
                strict: None,
            };
            let mut metadata = ToolMetadata::new(schema, "mcp");
            metadata.origin = ToolOrigin::Mcp {
                server_id: server_id.into(),
                remote_tool_name: remote_name.clone(),
            };
            metadata.icons = convert_mcp_icons(remote.icons.as_deref());
            metadata.emoji = "🔌";
            metadata.policy.parallel_safe = readonly;
            metadata.policy.idempotent = readonly;
            metadata.policy.side_effect = if readonly {
                SideEffect::Read
            } else {
                SideEffect::Network
            };
            let handler = Arc::new(
                Tool::client(
                    metadata,
                    McpTool {
                        connection: connection.clone(),
                        remote_name: remote_name.clone(),
                    },
                )
                .with_resource(&connection),
            );
            tools.push(DiscoveredMcpTool {
                remote_name,
                annotations,
                handler,
            });
        }
        drop(client);
        Ok(DiscoveredMcpServer { installed, tools })
    }
}
pub struct DiscoveredMcpTool {
    pub remote_name: String,
    pub annotations: Value,
    pub handler: Arc<Tool>,
}
pub struct DiscoveredMcpServer {
    pub installed: InstalledMcpServer,
    pub tools: Vec<DiscoveredMcpTool>,
}
struct McpTool {
    connection: ResourceHandle<McpConnectionSpec>,
    remote_name: String,
}
#[async_trait]
impl ToolExecutor for McpTool {
    async fn execute(
        &self,
        args: Value,
        call: &Invocation,
    ) -> Result<ToolOutput, crate::tools::core::error::ToolError> {
        let client = call.resource(&self.connection)?;
        let result = client.call_tool(&self.remote_name, args).await?;
        let failed = result.is_error.unwrap_or(false);
        let value = serde_json::to_value(result).map_err(anyhow::Error::from)?;
        if failed {
            return Err(crate::tools::core::error::ToolError::other(
                value.to_string(),
            ));
        }
        Ok(ToolOutput::Json(value))
    }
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
            "mcp-github_enterprise-create_issue"
        );
    }

    #[test]
    fn adds_stable_suffix_when_sanitized_mcp_tool_names_collide() {
        let mut used_names = BTreeSet::new();
        assert_eq!(
            unique_mcp_tool_name(&mut used_names, "GitHub", "Create Issue"),
            "mcp-github-create_issue"
        );

        let duplicate = unique_mcp_tool_name(&mut used_names, "GitHub", "Create-Issue");
        assert!(duplicate.starts_with("mcp-github-create_issue_"));
        assert_ne!(duplicate, "mcp-github-create_issue");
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
