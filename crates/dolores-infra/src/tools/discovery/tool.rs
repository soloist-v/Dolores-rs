use super::{GlobalToolCatalogStore, ServerToolCatalogUpdate, definition_hash};
use crate::database::model::{GlobalToolCatalogData, ToolCatalogData};
use crate::tools::core::error::ToolError;
use crate::tools::mcp::{DiscoveredMcpServer, McpManager, McpRuntime};
use crate::tools::{
    Invocation, SideEffect, ToolExecutionMode, ToolOrigin, ToolOutput, ToolPresentationSnapshot,
    ToolSchema,
};
use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;

pub(crate) const NAME: &str = "tool_discovery";
pub(crate) const TOOLSET: &str = "discovery";
pub(crate) const EMOJI: &str = "\u{1f50e}";
const DEFAULT_PAGE_SIZE: usize = 10;
const MAX_PAGE_SIZE: usize = 20;
const MAX_LOADED_TOOLS: usize = 64;
const MAX_SCHEMA_BYTES: usize = 256 * 1024;

pub struct ToolDiscovery {
    manager: McpManager,
    runtime: McpRuntime,
    catalog: GlobalToolCatalogStore,
}

#[derive(Debug, Deserialize)]
struct DiscoveryArgs {
    action: String,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    server_id: Option<String>,
    #[serde(default)]
    tool_names: Option<Vec<String>>,
    #[serde(default)]
    page_size: Option<usize>,
    #[serde(default)]
    next: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct ListCursor {
    version: u8,
    catalog_generation: i64,
    last_name: String,
    last_server_id: String,
}

impl ToolDiscovery {
    pub fn new(manager: McpManager, runtime: McpRuntime, catalog: GlobalToolCatalogStore) -> Self {
        Self {
            manager,
            runtime,
            catalog,
        }
    }

    async fn search(&self, args: &DiscoveryArgs, ctx: &Invocation) -> Result<Value, ToolError> {
        let query = required_text(args.query.as_deref(), "query")?;
        let allowed = ctx.scope.discovery_permissions.clone();
        let matches = self.catalog.search(query, &allowed, 10).await?;
        Ok(json!({ "servers": matches }))
    }

    async fn list(&self, args: &DiscoveryArgs, ctx: &Invocation) -> Result<Value, ToolError> {
        let page_size = args
            .page_size
            .unwrap_or(DEFAULT_PAGE_SIZE)
            .clamp(1, MAX_PAGE_SIZE);
        let generation = self.catalog.generation().await?;
        let cursor = args.next.as_deref().map(decode_cursor).transpose()?;
        if let Some(cursor) = &cursor
            && cursor.catalog_generation != generation
        {
            return Err(invalid_args(
                "next",
                "cursor_expired: the tool directory changed; restart from the first page",
            ));
        }
        let allowed = ctx.scope.discovery_permissions.clone();
        let loaded = self.runtime.loaded_server_ids(&ctx.scope);
        let after = cursor
            .as_ref()
            .map(|cursor| (cursor.last_name.as_str(), cursor.last_server_id.as_str()));
        let mut servers = self
            .catalog
            .list_servers(after, &allowed, &loaded, page_size + 1)
            .await?;
        let has_more = servers.len() > page_size;
        servers.truncate(page_size);
        let next = if has_more {
            servers.last().map(|server| {
                encode_cursor(&ListCursor {
                    version: 1,
                    catalog_generation: generation,
                    last_name: server.normalized_name.clone(),
                    last_server_id: server.server_id.clone(),
                })
            })
        } else {
            None
        };
        Ok(json!({
            "servers": servers,
            "next": next,
            "has_more": has_more,
            "loaded_server_ids": loaded,
        }))
    }

    async fn load(&self, args: &DiscoveryArgs, ctx: &Invocation) -> Result<Value, ToolError> {
        let server_id = required_text(args.server_id.as_deref(), "server_id")?;
        let _edit = ctx.scope.edit.lock().await;
        let discovered = match self.runtime.load(&self.manager, server_id, ctx).await {
            Ok(discovered) => discovered,
            Err(error) => {
                let _ = self
                    .catalog
                    .record_server_error(server_id, &error.to_string())
                    .await;
                return Err(error.into());
            }
        };
        let catalog_tools = catalog_tools_from_discovered(&discovered);
        match self
            .catalog
            .replace_server_tools_if_current(&discovered.installed, &catalog_tools)
            .await?
        {
            ServerToolCatalogUpdate::Changed(generation) => {
                crate::events::notify::service_notify(
                    crate::events::notify::ServiceNotification::tool_directory_changed(
                        server_id, generation,
                    ),
                );
            }
            ServerToolCatalogUpdate::Unchanged => {}
            ServerToolCatalogUpdate::Stale => {
                return Err(ToolError::other(format!(
                    "MCP server configuration changed while loading tools: {server_id}; retry with a new agent"
                )));
            }
        }

        let available = discovered
            .tools
            .iter()
            .map(|tool| tool.remote_name.clone())
            .collect::<BTreeSet<_>>();
        let requested = args.tool_names.as_ref().map(|names| {
            names
                .iter()
                .map(|name| name.trim().to_string())
                .filter(|name| !name.is_empty())
                .collect::<BTreeSet<_>>()
        });
        let selected_names = requested.clone().unwrap_or_else(|| available.clone());
        let missing_tools = selected_names
            .difference(&available)
            .cloned()
            .collect::<Vec<_>>();
        if !missing_tools.is_empty() {
            return Ok(json!({
                "loaded": false,
                "server_id": server_id,
                "missing_tools": missing_tools,
                "available_tools": available,
            }));
        }

        let selected = discovered
            .tools
            .iter()
            .filter(|tool| selected_names.contains(&tool.remote_name))
            .map(|tool| Arc::clone(&tool.handler))
            .collect::<Vec<_>>();
        let existing = self.runtime.exposed_tools(&ctx.scope, server_id);
        let new_count = selected_names.difference(&existing).count();
        if self.runtime.loaded_tool_count(&ctx.scope) + new_count > MAX_LOADED_TOOLS {
            return Err(invalid_args(
                "tool_names",
                "loaded MCP tool limit reached; select fewer tools or unload tools first",
            ));
        }
        let schema_bytes = selected
            .iter()
            .map(|tool| serde_json::to_vec(&tool.schema()).map(|value| value.len()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| ToolError::other(error.to_string()))?
            .into_iter()
            .sum::<usize>();
        if schema_bytes > MAX_SCHEMA_BYTES {
            return Err(invalid_args(
                "tool_names",
                "selected MCP schemas exceed the per-load byte limit",
            ));
        }

        ctx.scope.view.lock().validate_batch(&selected)?;
        ctx.scope.domain.register(&selected)?;
        let snapshots = presentation_snapshots(&selected);
        ToolCatalogData::upsert_active(ctx.scope.session()?.conversation_pool(), &snapshots)
            .await?;
        let committed = ctx.scope.domain.while_open(|| {
            ctx.scope.check_authorized(NAME)?;
            let mut view = ctx.scope.view.lock();
            view.register_batch(selected)?;
            if Arc::make_mut(&mut view.servers).insert(server_id.to_string()) {
                view.revision += 1;
            }
            Ok(())
        });
        if let Err(error) = committed {
            ToolCatalogData::mark_inactive(
                ctx.scope.session()?.conversation_pool(),
                &snapshots
                    .iter()
                    .map(|item| item.origin.clone())
                    .collect::<Vec<_>>(),
            )
            .await?;
            return Err(error.into());
        }
        ctx.scope.notify_changed();
        let exposed = self.runtime.exposed_tools(&ctx.scope, server_id);
        Ok(json!({
            "loaded": true,
            "server_id": server_id,
            "exposed_tools": exposed,
            "schema_bytes": schema_bytes,
            "missing_tools": [],
        }))
    }

    async fn unload(&self, args: &DiscoveryArgs, ctx: &Invocation) -> Result<Value, ToolError> {
        let server_id = required_text(args.server_id.as_deref(), "server_id")?;
        let _edit = ctx.scope.edit.lock().await;
        let requested = args.tool_names.as_ref().map(|names| {
            names
                .iter()
                .map(|name| name.trim().to_string())
                .filter(|name| !name.is_empty())
                .collect::<BTreeSet<_>>()
        });
        let (registered_names, origins, remote_names) = {
            let registry = ctx.scope.view.lock();
            let mut registered_names = Vec::new();
            let mut origins = Vec::new();
            let mut remote_names = BTreeSet::new();
            for (registered_name, tool) in registry.iter() {
                let ToolOrigin::Mcp {
                    server_id: origin_server,
                    remote_tool_name,
                } = tool.origin()
                else {
                    continue;
                };
                if origin_server != server_id
                    || requested
                        .as_ref()
                        .is_some_and(|names| !names.contains(&remote_tool_name))
                {
                    continue;
                }
                registered_names.push(registered_name.to_string());
                origins.push(ToolOrigin::Mcp {
                    server_id: origin_server,
                    remote_tool_name: remote_tool_name.clone(),
                });
                remote_names.insert(remote_tool_name);
            }
            (registered_names, origins, remote_names)
        };
        ToolCatalogData::mark_inactive(ctx.scope.session()?.conversation_pool(), &origins).await?;
        {
            let mut registry = ctx.scope.view.lock();
            for name in &registered_names {
                let Some(tool) = registry.remove(name) else {
                    continue;
                };
                if !matches!(
                    tool.origin(),
                    ToolOrigin::Mcp { ref server_id, .. } if server_id == required_text(args.server_id.as_deref(), "server_id")?
                ) {
                    return Err(ToolError::other(
                        "tool registry changed during MCP unload validation",
                    ));
                }
            }
            let any_remaining=registry.iter().any(|(_,tool)| matches!(tool.origin(),ToolOrigin::Mcp{server_id:ref origin,..} if origin==server_id));
            if requested.is_none() || !any_remaining {
                if Arc::make_mut(&mut registry.servers).remove(server_id) {
                    registry.revision += 1;
                }
            }
        }
        ctx.scope.notify_changed();
        let removed = remote_names.clone();
        let missing_tools = requested
            .unwrap_or_default()
            .difference(&remote_names)
            .cloned()
            .collect::<Vec<_>>();
        Ok(json!({
            "server_id": server_id,
            "removed_tools": removed,
            "missing_tools": missing_tools,
            "still_exposed_tools": self.runtime.exposed_tools(&ctx.scope, server_id),
        }))
    }
}

impl ToolDiscovery {
    pub(crate) fn into_tool(self) -> crate::tools::Tool {
        let schema = { catalog_schema() };
        let mut metadata = crate::tools::ToolMetadata::new(schema, TOOLSET);
        metadata.policy.mode = ToolExecutionMode::Barrier;
        metadata.policy.side_effect = SideEffect::Network;
        metadata.emoji = EMOJI;
        metadata.policy.orchestration = true;
        crate::tools::Tool::client(metadata, self)
    }
}

#[async_trait]
impl crate::tools::ToolExecutor for ToolDiscovery {
    async fn execute(&self, arguments: Value, ctx: &Invocation) -> Result<ToolOutput, ToolError> {
        let args: DiscoveryArgs = serde_json::from_value(arguments)
            .map_err(|error| invalid_args("arguments", &error.to_string()))?;
        let value = match args.action.trim() {
            "search" => self.search(&args, ctx).await?,
            "list" => self.list(&args, ctx).await?,
            "load" => self.load(&args, ctx).await?,
            "unload" => self.unload(&args, ctx).await?,
            action => {
                return Err(invalid_args(
                    "action",
                    &format!("unsupported action: {action}"),
                ));
            }
        };
        Ok(ToolOutput::Json(value))
    }
}

pub(crate) fn catalog_schema() -> ToolSchema {
    ToolSchema {
        name: NAME.to_string(),
        description: "Search, list, load, or unload deferred MCP tools. Search and list use the cached directory; load connects to one server and refreshes its live tool list.".to_string(),
        parameters: json!({
            "type": "object",
            "properties": {
                "action": { "type": "string", "enum": ["search", "list", "load", "unload"] },
                "query": { "type": "string" },
                "server_id": { "type": "string" },
                "tool_names": { "type": "array", "items": { "type": "string" } },
                "page_size": { "type": "integer", "minimum": 1, "maximum": 20 },
                "next": { "type": ["string", "null"] }
            },
            "required": ["action"],
            "additionalProperties": false
        }),
        strict: Some(true),
    }
}

pub fn catalog_tools_from_discovered(
    discovered: &DiscoveredMcpServer,
) -> Vec<GlobalToolCatalogData> {
    discovered
        .tools
        .iter()
        .map(|tool| {
            let schema = tool.handler.schema();
            let origin = tool.handler.origin();
            let icons = tool.handler.icons().unwrap_or_default().to_vec();
            let descriptor = json!({
                "origin": origin,
                "name": schema.name,
                "description": schema.description,
                "input_schema": schema.parameters,
                "annotations": tool.annotations,
                "emoji": tool.handler.emoji(),
                "icons": icons,
            });
            GlobalToolCatalogData {
                origin,
                server_id: discovered.installed.registration.id.clone(),
                remote_name: tool.remote_name.clone(),
                registered_name: schema.name,
                toolset: tool.handler.toolset().to_string(),
                description: schema.description,
                input_schema: schema.parameters,
                annotations: tool.annotations.clone(),
                emoji: tool.handler.emoji().to_string(),
                icons,
                definition_hash: definition_hash(&descriptor),
                active: true,
            }
        })
        .collect()
}

fn presentation_snapshots(tools: &[Arc<crate::tools::Tool>]) -> Vec<ToolPresentationSnapshot> {
    tools
        .iter()
        .map(|tool| ToolPresentationSnapshot {
            registered_name: tool.name().to_string(),
            origin: tool.origin(),
            emoji: tool.emoji().to_string(),
            icons: tool.icons().unwrap_or_default().to_vec(),
        })
        .collect()
}

fn required_text<'a>(value: Option<&'a str>, field: &str) -> Result<&'a str, ToolError> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid_args(field, "must be a non-empty string"))
}

fn invalid_args(field: &str, message: &str) -> ToolError {
    ToolError::InvalidArgs {
        tool: NAME.to_string(),
        message: format!("{field}: {message}"),
    }
}

fn encode_cursor(cursor: &ListCursor) -> String {
    URL_SAFE_NO_PAD.encode(serde_json::to_vec(cursor).unwrap_or_default())
}

fn decode_cursor(value: &str) -> Result<ListCursor, ToolError> {
    let bytes = URL_SAFE_NO_PAD
        .decode(value)
        .map_err(|_| invalid_args("next", "invalid cursor encoding"))?;
    let cursor: ListCursor = serde_json::from_slice(&bytes)
        .map_err(|_| invalid_args("next", "invalid cursor payload"))?;
    if cursor.version != 1 {
        return Err(invalid_args("next", "unsupported cursor version"));
    }
    Ok(cursor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ConfigTemplateContext;
    use crate::database::crud::open_sqlite_pool;
    use crate::database::model::{
        CommandInputAdapterCfg, CommandServerCfg, CommandSubcommandCfg, McpServerManifest,
        McpServerRegistration, McpServerSpec, OutputAdapterCfg, Table,
        create_tool_directory_schema,
    };
    use std::collections::{BTreeMap, BTreeSet};

    fn command_tool() -> CommandSubcommandCfg {
        CommandSubcommandCfg {
            name: "create_issue".into(),
            description: "Create repository issues".into(),
            readonly: false,
            command_path: vec!["issue".into(), "create".into()],
            args: Vec::new(),
            input_schema: json!({"type": "object", "properties": {}}),
            input: CommandInputAdapterCfg::Arguments,
            output: OutputAdapterCfg::Raw,
            success_exit_codes: BTreeSet::from([0]),
            timeout_ms: None,
        }
    }

    #[tokio::test]
    async fn load_refreshes_and_registers_then_unload_removes_mcp_tool() {
        let temp = tempfile::tempdir().unwrap();
        let data_root = temp.path().join("data");
        let mcp_root = data_root.join("mcp-servers");
        let server_home = mcp_root.join("github");
        let session_dir = data_root.join("session");
        let workspace = data_root.join("workspace");
        for path in [&server_home, &session_dir, &workspace] {
            tokio::fs::create_dir_all(path).await.unwrap();
        }
        let manifest = McpServerManifest::new(
            "github".into(),
            "GitHub".into(),
            "Repository hosting".into(),
            vec!["git".into(), "issues".into()],
            McpServerSpec::Command(CommandServerCfg {
                program: "program-that-is-not-run-during-discovery".into(),
                base_args: Vec::new(),
                cwd: None,
                env: BTreeMap::new(),
                default_timeout_ms: 1_000,
                tools: vec![command_tool()],
            }),
        );
        manifest.write(&server_home).await.unwrap();
        let registration = McpServerRegistration::new_unpersisted("github".into());
        let installed = crate::database::model::InstalledMcpServer {
            manifest,
            registration,
        };
        let global_pool = open_sqlite_pool(&data_root.join("data.db")).await.unwrap();
        create_tool_directory_schema(&global_pool).await.unwrap();
        let session_pool = open_sqlite_pool(&session_dir.join("session.db"))
            .await
            .unwrap();
        ToolCatalogData::create_schema(&session_pool).await.unwrap();
        let catalog = GlobalToolCatalogStore::new(global_pool.clone());
        catalog
            .sync_servers(std::slice::from_ref(&installed))
            .await
            .unwrap();
        let manager = McpManager::new(
            vec![installed],
            ConfigTemplateContext {
                exe_dir: data_root.clone(),
                data_home: data_root.clone(),
                mcp_servers_dir: mcp_root,
                session_dir: session_dir.clone(),
                workspace,
            },
            global_pool,
        );
        let runtime = McpRuntime::default();
        let discovery = ToolDiscovery::new(manager, runtime.clone(), catalog.clone());
        let mut ctx = Invocation::for_tool(NAME);
        let session =
            crate::storage::SessionStore::open("session".into(), &session_dir, Some(session_pool))
                .await
                .unwrap();
        ctx.scope =
            crate::tools::Scope::root(session, vec![], BTreeSet::from(["github".into()])).unwrap();
        ctx.agent_id = "session".into();
        let discovery = discovery.into_tool();
        let owner = crate::tools::ToolRuntimeOwner::new(ctx.scope.domain.clone());
        let mut child_ctx = ctx.clone();
        child_ctx.scope = ctx
            .scope
            .fork(
                ctx.scope
                    .session()
                    .unwrap()
                    .create_subsession()
                    .await
                    .unwrap(),
                crate::database::model::AgentKind::Sub,
                &[],
            )
            .unwrap();
        child_ctx.agent_id = child_ctx.scope.id.clone();
        child_ctx.invocation_id = uuid::Uuid::now_v7().to_string();
        let load = json!({"action":"load","server_id":"github","tool_names":["create_issue"]});
        let (parent_load, child_load) = tokio::join!(
            discovery.execute(load.clone(), &ctx),
            discovery.execute(load.clone(), &child_ctx)
        );
        parent_load.unwrap();
        child_load.unwrap();
        let canonical = ctx
            .scope
            .view
            .lock()
            .get_cloned("mcp-github-create_issue")
            .unwrap();
        assert!(Arc::ptr_eq(
            &canonical,
            &child_ctx
                .scope
                .view
                .lock()
                .get_cloned("mcp-github-create_issue")
                .unwrap()
        ));
        assert_eq!(ctx.scope.runtime_state().resources.len(), 1);
        assert!(
            ctx.scope
                .view
                .lock()
                .get("mcp-github-create_issue")
                .is_some()
        );
        assert!(runtime.loaded_server_ids(&ctx.scope).contains("github"));
        let matches = catalog
            .search("issues", &BTreeSet::from(["github".to_string()]), 10)
            .await
            .unwrap();
        assert_eq!(matches[0].tools[0].remote_name, "create_issue");

        discovery
            .execute(json!({"action": "unload", "server_id": "github"}), &ctx)
            .await
            .unwrap();
        assert!(
            ctx.scope
                .view
                .lock()
                .get("mcp-github-create_issue")
                .is_none()
        );
        assert!(!runtime.loaded_server_ids(&ctx.scope).contains("github"));
        assert!(
            runtime
                .loaded_server_ids(&child_ctx.scope)
                .contains("github")
        );
        assert!(Arc::ptr_eq(
            &canonical,
            &child_ctx
                .scope
                .view
                .lock()
                .get_cloned("mcp-github-create_issue")
                .unwrap()
        ));
        discovery.execute(load, &ctx).await.unwrap();
        assert!(Arc::ptr_eq(
            &canonical,
            &ctx.scope
                .view
                .lock()
                .get_cloned("mcp-github-create_issue")
                .unwrap()
        ));
        assert!(
            owner
                .shutdown(tokio::time::Instant::now() + std::time::Duration::from_secs(2))
                .await
                .complete
        );
    }
}
