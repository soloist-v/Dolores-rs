use super::{
    client::McpClient, definition::ServerDefinition, resolver::resolve_server_with_credential,
};
use crate::{
    config::ConfigTemplateContext,
    database::model::{AgentKind, InstalledMcpServer, McpServerCredential},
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
    definitions:
        Arc<parking_lot::RwLock<std::collections::BTreeMap<String, Arc<ServerDefinition>>>>,
    context: ConfigTemplateContext,
    pool: SqlitePool,
    probe_scope: Option<Arc<crate::tools::Scope>>,
}

pub(crate) struct McpConnectionSpec {
    pub definition: Arc<ServerDefinition>,
    pool: SqlitePool,
}
#[async_trait]
impl ResourceSpec for McpConnectionSpec {
    type State = McpClient;
    async fn start(&self, context: &StartContext) -> anyhow::Result<McpClient> {
        anyhow::ensure!(
            !context.cancellation.is_cancelled(),
            "MCP startup cancelled"
        );
        let resolved = resolve_server_with_credential(
            &self.pool,
            &self.definition.context,
            &self.definition.installed,
            self.definition.credential.as_ref(),
        )
        .await?;
        anyhow::ensure!(
            !context.cancellation.is_cancelled(),
            "MCP startup cancelled"
        );
        let client = tokio::select! {
            _ = context.cancellation.cancelled() => anyhow::bail!("MCP startup cancelled"),
            result = McpClient::connect(resolved) => result?,
        };
        if context.cancellation.is_cancelled() {
            client.close().await?;
            anyhow::bail!("MCP resource startup cancelled");
        }
        Ok(client)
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
    ) -> anyhow::Result<Self> {
        let mut definitions = std::collections::BTreeMap::new();
        for installed in servers {
            let id = installed.registration.id.clone();
            let definition = Arc::new(ServerDefinition::new(
                installed,
                context.clone(),
                None,
                None,
                true,
            )?);
            anyhow::ensure!(
                definitions.insert(id.clone(), definition).is_none(),
                "duplicate MCP definition: {id}"
            );
        }
        Ok(Self {
            definitions: Arc::new(parking_lot::RwLock::new(definitions)),
            context,
            pool,
            probe_scope: None,
        })
    }
    pub fn with_probe_scope(mut self, scope: Arc<crate::tools::Scope>) -> Self {
        self.probe_scope = Some(scope);
        self
    }
    pub fn installed_servers(&self) -> Vec<InstalledMcpServer> {
        self.definitions
            .read()
            .values()
            .map(|d| d.installed.clone())
            .collect()
    }
    pub(crate) fn definition(&self, id: &str) -> anyhow::Result<Arc<ServerDefinition>> {
        self.definitions
            .read()
            .get(id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("MCP server unavailable: {id}"))
    }
    pub(crate) fn insert(&self, definition: Arc<ServerDefinition>) {
        self.definitions
            .write()
            .insert(definition.installed.registration.id.clone(), definition);
    }
    pub(crate) fn context(&self) -> &ConfigTemplateContext {
        &self.context
    }
    pub(crate) fn pool(&self) -> &SqlitePool {
        &self.pool
    }
    pub fn with_credential(self, credential: Option<McpServerCredential>) -> anyhow::Result<Self> {
        if let Some(credential) = credential {
            let mut matched = false;
            for installed in self.installed_servers() {
                let reference = match &installed.manifest.server {
                    crate::database::model::McpServerSpec::StreamableHttp(cfg)
                    | crate::database::model::McpServerSpec::Sse(cfg) => cfg.credential.as_deref(),
                    _ => None,
                };
                if reference != Some(credential.id.as_str()) {
                    continue;
                }
                let definition = ServerDefinition::new(
                    installed,
                    self.context.clone(),
                    Some(credential.clone()),
                    None,
                    false,
                )?;
                self.insert(Arc::new(definition));
                matched = true;
            }
            anyhow::ensure!(
                matched,
                "inline MCP credential does not match an HTTP credential reference"
            );
        }
        Ok(self)
    }
    pub(crate) fn draft_count(&self) -> usize {
        self.definitions
            .read()
            .values()
            .filter(|definition| !definition.saved())
            .count()
    }
    pub fn allowed_server_ids(&self, kind: AgentKind) -> BTreeSet<String> {
        self.installed_servers()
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
        self.connection_with_id(
            server_id,
            format!("mcp:{server_id}:{}", uuid::Uuid::now_v7()),
        )
    }
    fn connection_with_id(
        &self,
        server_id: &str,
        resource_id: String,
    ) -> anyhow::Result<ResourceHandle<McpConnectionSpec>> {
        let definition = self.definition(server_id)?;
        anyhow::ensure!(
            definition.installed.registration.enabled,
            "MCP server is disabled: {server_id}"
        );
        Ok(ResourceHandle::new(
            resource_id,
            McpConnectionSpec {
                definition,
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
            mcp_bindings: Arc::default(),
            stop_requested: None,
            admission: None,
            model_binding: None,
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
        let definition = connection.spec().definition.clone();
        let installed = definition.installed.clone();
        let client = connection.lease().await?;
        let remote_tools = client.list_tools().await?;
        let mut used_names = BTreeSet::new();
        let mut tools = Vec::new();
        for remote in remote_tools {
            if !client.allows_tool(remote.name.as_ref()) {
                continue;
            }
            let remote_name = remote.name.to_string();
            let name = unique_mcp_tool_name(&mut used_names, &installed.manifest.id, &remote_name);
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
                        definition: definition.clone(),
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
        Ok(DiscoveredMcpServer {
            installed,
            tools,
            definition,
        })
    }
}
pub struct DiscoveredMcpTool {
    pub remote_name: String,
    pub annotations: Value,
    pub handler: Arc<Tool>,
}
pub struct DiscoveredMcpServer {
    pub(crate) definition: Arc<ServerDefinition>,
    pub installed: InstalledMcpServer,
    pub tools: Vec<DiscoveredMcpTool>,
}
struct McpTool {
    definition: Arc<ServerDefinition>,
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
        let result = client
            .call_tool_cancelable(
                &self.remote_name,
                args,
                call.stop_requested.clone().unwrap_or_default(),
            )
            .await?;
        let failed = result.is_error.unwrap_or(false);
        let value = serde_json::to_value(result).map_err(anyhow::Error::from)?;
        if failed {
            return Err(crate::tools::core::error::ToolError::other(
                value.to_string(),
            ));
        }
        let output = mcp_output(value)?;
        self.definition.record_success(&self.remote_name, call);
        Ok(output)
    }
}
/// Preserve MCP ordering and typed images instead of hiding them in JSON.
fn mcp_output(mut value: Value) -> anyhow::Result<ToolOutput> {
    use rig_core::message::{ImageDetail, ToolResultContent};
    let blocks = value
        .get_mut("content")
        .and_then(Value::as_array_mut)
        .map(std::mem::take)
        .unwrap_or_default();
    let mut parts = vec![];
    for block in blocks {
        match block["type"].as_str() {
            Some("image") => {
                let mime = block["mimeType"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("MCP image missing mimeType"))?;
                let media = crate::input::image_media_type(mime)
                    .ok_or_else(|| anyhow::anyhow!("unsupported MCP image MIME type {mime}"))?;
                let data = block["data"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("MCP image missing data"))?;
                parts.push(ToolResultContent::image_base64(
                    data.to_owned(),
                    Some(media),
                    Some(ImageDetail::Auto),
                ));
            }
            Some("text") => parts.push(ToolResultContent::text(
                block["text"].as_str().unwrap_or_default(),
            )),
            _ => parts.push(ToolResultContent::json(block)),
        }
    }
    if value
        .as_object()
        .is_some_and(|o| o.keys().any(|k| k != "content" && k != "isError"))
    {
        value.as_object_mut().unwrap().remove("content");
        parts.push(ToolResultContent::json(value));
    }
    Ok(ToolOutput::Content(parts))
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
    fn mcp_images_remain_typed_and_ordered() {
        use rig_core::message::ToolResultContent;
        let output=mcp_output(serde_json::json!({"content":[{"type":"text","text":"before"},{"type":"image","mimeType":"image/png","data":"cG5n"},{"type":"text","text":"after"}],"structuredContent":{"status":"ok"}})).unwrap();
        let parts = output.result();
        assert!(matches!(&parts[0],ToolResultContent::Text(t) if t.text=="before"));
        assert!(matches!(&parts[1], ToolResultContent::Image(_)));
        assert!(matches!(&parts[2],ToolResultContent::Text(t) if t.text=="after"));
        assert!(
            matches!(&parts[3],ToolResultContent::Json{value} if value["structuredContent"]["status"]=="ok")
        );
    }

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
