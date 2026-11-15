use super::McpManagement;
use crate::{
    database::model::{
        InstalledMcpServer, McpClientPolicy, McpServerManifest, McpServerRegistration,
        McpServerSpec, ToolCatalogData,
    },
    tools::{
        Invocation, ToolOrigin, ToolPresentationSnapshot,
        mcp::{
            definition::{DraftHome, ServerDefinition},
            persistence,
        },
    },
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, atomic::AtomicBool},
};

impl McpManagement {
    pub(super) async fn check_admission(&self, call: &Invocation) -> Result<()> {
        ensure!(
            !call.scope.is_cancelled()
                && !call
                    .stop_requested
                    .as_ref()
                    .is_some_and(|c| c.is_cancelled()),
            "MCP operation cancelled"
        );
        call.scope.check_authorized(super::NAME)?;
        if let Some(work) = &call.admission {
            work.wait_for_admission().await?;
        }
        Ok(())
    }
    async fn saved(&self, call: &Invocation) -> Result<Vec<InstalledMcpServer>> {
        Ok(crate::tools::mcp::get_mcp_servers(
            self.manager.pool(),
            self.manager.context(),
            &call.scope.id,
        )
        .await?
        .into_iter()
        .filter(|s| {
            s.registration
                .allowed_agent_kinds
                .contains(&call.scope.kind)
        })
        .collect())
    }
    async fn resolve(&self, id: &str, call: &Invocation) -> Result<Arc<ServerDefinition>> {
        ensure!(!id.trim().is_empty(), "server_id must not be empty");
        if let Ok(definition) = self.manager.definition(id)
            && !definition.saved()
        {
            return Ok(definition);
        }
        let installed = self
            .saved(call)
            .await?
            .into_iter()
            .find(|s| s.registration.id == id)
            .with_context(|| {
                format!("MCP service is unavailable or not allowed for this Agent: {id}")
            })?;
        if let Ok(existing) = self.manager.definition(id)
            && existing.installed == installed
        {
            return Ok(existing);
        }
        let definition = Arc::new(ServerDefinition::new(
            installed,
            self.manager.context().clone(),
            None,
            None,
            true,
        )?);
        if let Some(revision) = self.runtime.active_revision(id) {
            ensure!(
                revision == definition.revision,
                "MCP configuration changed; unload its old bindings from all users before loading the new revision"
            );
        }
        self.manager.insert(definition.clone());
        Ok(definition)
    }
    pub(super) async fn register(
        &self,
        id: String,
        name: String,
        description: String,
        tags: Vec<String>,
        server: McpServerSpec,
        client: McpClientPolicy,
        call: &Invocation,
    ) -> Result<String> {
        let manifest = McpServerManifest::new(id.clone(), name, description, tags, server);
        manifest.validate()?;
        ensure!(
            client.connect_timeout_ms != Some(0) && client.request_timeout_ms != Some(0),
            "MCP timeouts must be positive"
        );
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM mcp_servers WHERE id=?)")
                .bind(&id)
                .fetch_one(self.manager.pool())
                .await?;
        ensure!(
            !exists,
            "MCP id already exists in global settings; use load or choose another id"
        );
        if let Ok(existing) = self.manager.definition(&id)
            && existing.installed.manifest == manifest
            && existing.installed.registration.client == client
        {
            return Ok(id);
        }
        ensure!(
            self.runtime.active_revision(&id).is_none(),
            "MCP definition is in use; unload it and register the replacement on a subsequent model turn"
        );
        ensure!(
            self.manager.draft_count() < 128,
            "root MCP definition capacity reached"
        );
        self.check_admission(call).await?;
        let context = self.manager.context().clone();
        let path = tempfile::Builder::new()
            .prefix(".mcp-draft-")
            .tempdir_in(&context.mcp_servers_dir)?
            .keep();
        let home = Arc::new(DraftHome {
            path: path.clone(),
            retained: AtomicBool::new(false),
        });
        let mut registration = McpServerRegistration::new_unpersisted(id.clone());
        registration.home_dir = format!(
            "${{mcp_servers_dir}}/{}",
            path.file_name().unwrap().to_string_lossy()
        );
        registration.client = client;
        let definition = Arc::new(ServerDefinition::new(
            InstalledMcpServer {
                manifest,
                registration,
            },
            context,
            None,
            Some(home),
            false,
        )?);
        self.manager.insert(definition);
        Ok(id)
    }
    pub(super) async fn load(
        &self,
        id: &str,
        names: Option<&[String]>,
        call: &Invocation,
    ) -> Result<Value> {
        let definition = self.resolve(id, call).await?;
        let loaded = self.runtime.load(&self.manager, id, call).await?;
        ensure!(
            loaded.definition.revision == definition.revision,
            "MCP revision changed during load; retry"
        );
        *definition.catalog.lock() = Some(crate::tools::discovery::catalog_tools_from_discovered(
            &loaded,
        ));
        // Temporary discovery never updates the global directory.
        if definition.saved() {
            let catalog =
                crate::tools::discovery::GlobalToolCatalogStore::new(self.manager.pool().clone());
            let tools = definition.catalog.lock().clone().unwrap_or_default();
            match catalog
                .replace_server_tools_if_current(&loaded.installed, &tools)
                .await?
            {
                crate::tools::discovery::ServerToolCatalogUpdate::Changed(generation) => {
                    crate::events::notify::service_notify(
                        crate::events::notify::ServiceNotification::tool_directory_changed(
                            id, generation,
                        ),
                    )
                }
                crate::tools::discovery::ServerToolCatalogUpdate::Stale => {
                    bail!("MCP configuration changed while loading; retry its current revision")
                }
                _ => {}
            }
        }
        let available = loaded
            .tools
            .iter()
            .map(|t| t.remote_name.clone())
            .collect::<BTreeSet<_>>();
        let requested = names
            .map(|n| n.iter().cloned().collect::<BTreeSet<_>>())
            .unwrap_or_else(|| available.clone());
        let missing = requested
            .difference(&available)
            .cloned()
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            bail!(
                "unknown MCP tool names: {}; available: {}",
                missing.join(", "),
                available.into_iter().collect::<Vec<_>>().join(", ")
            );
        }
        let selected = loaded
            .tools
            .iter()
            .filter(|t| requested.contains(&t.remote_name))
            .map(|t| t.handler.clone())
            .collect::<Vec<_>>();
        let current = self.runtime.exposed_tools(&call.scope, id);
        ensure!(
            self.runtime.loaded_tool_count(&call.scope) + requested.difference(&current).count()
                <= 64,
            "loaded MCP tool limit reached; select fewer tools or unload unused tools"
        );
        let schema_bytes = selected
            .iter()
            .map(|t| serde_json::to_vec(&t.schema()).map(|s| s.len()))
            .collect::<std::result::Result<Vec<_>, _>>()?
            .into_iter()
            .sum::<usize>();
        ensure!(
            schema_bytes <= 256 * 1024,
            "selected MCP schemas exceed 256 KiB; select fewer tools"
        );
        call.scope.view.lock().validate_batch(&selected)?;
        call.scope.domain.register(&selected)?;
        let snapshots = selected
            .iter()
            .map(|t| ToolPresentationSnapshot {
                registered_name: t.name().into(),
                origin: t.origin(),
                emoji: t.emoji().into(),
                icons: t.icons().unwrap_or_default().to_vec(),
            })
            .collect::<Vec<_>>();
        ToolCatalogData::upsert_active(call.scope.session()?.conversation_pool(), &snapshots)
            .await?;
        self.check_admission(call).await?;
        call.scope.domain.while_open(|| {
            call.scope.check_authorized(super::NAME)?;
            let mut view = call.scope.view.lock();
            view.register_batch(selected)?;
            Arc::make_mut(&mut view.mcp_bindings).insert(id.into(), loaded.binding.clone());
            view.revision += 1;
            Ok(())
        })?;
        call.scope.notify_changed();
        Ok(
            json!({"server_id":id,"revision":definition.revision,"persisted":definition.saved(),"server_home":definition.installed.registration.resolve_home_dir(&definition.context.data_home,&definition.context.mcp_servers_dir)?,"loaded":true,"exposed_tools":self.runtime.exposed_tools(&call.scope,id),"available_tools":available,"schema_bytes":schema_bytes,"verified_tools":definition.verified.lock().keys().cloned().collect::<Vec<_>>()}),
        )
    }
    pub(super) async fn unload(
        &self,
        id: &str,
        names: Option<&[String]>,
        call: &Invocation,
    ) -> Result<Value> {
        ensure!(!id.trim().is_empty(), "server_id must not be empty");
        let requested = names.map(|n| n.iter().cloned().collect::<BTreeSet<_>>());
        let removed = call
            .scope
            .tools()
            .into_iter()
            .filter_map(|tool| match tool.origin() {
                ToolOrigin::Mcp {
                    server_id,
                    remote_tool_name,
                } if server_id == id
                    && requested
                        .as_ref()
                        .is_none_or(|n| n.contains(&remote_tool_name)) =>
                {
                    Some((tool.name().to_owned(), tool.origin(), remote_tool_name))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        ToolCatalogData::mark_inactive(
            call.scope.session()?.conversation_pool(),
            &removed.iter().map(|t| t.1.clone()).collect::<Vec<_>>(),
        )
        .await?;
        self.check_admission(call).await?;
        {
            let mut view = call.scope.view.lock();
            for (name, _, _) in &removed {
                view.remove(name);
            }
            let remains = view.iter().any(
                |(_, t)| matches!(t.origin(), ToolOrigin::Mcp {server_id,..} if server_id == id),
            );
            if names.is_none() || (!removed.is_empty() && !remains) {
                Arc::make_mut(&mut view.mcp_bindings).remove(id);
                view.revision += 1;
            }
        }
        call.scope.notify_changed();
        Ok(
            json!({"server_id":id,"removed_tools":removed.iter().map(|t| &t.2).collect::<Vec<_>>(),"still_exposed_tools":self.runtime.exposed_tools(&call.scope,id)}),
        )
    }
    pub(super) async fn persist(
        &self,
        id: &str,
        revision: &str,
        call: &Invocation,
    ) -> Result<Value> {
        let definition = self.resolve(id, call).await?;
        ensure!(
            definition.revision == revision,
            "MCP revision mismatch; test the current configuration before persist"
        );
        self.check_admission(call).await?;
        persistence::persist(self.manager.pool(), &definition).await?;
        Ok(
            json!({"server_id":id,"revision":revision,"persisted":true,"verified_tools":definition.verified.lock().keys().cloned().collect::<Vec<_>>()}),
        )
    }
    pub(super) async fn list(
        &self,
        query: Option<&str>,
        offset: usize,
        limit: usize,
        call: &Invocation,
    ) -> Result<Value> {
        let mut definitions = BTreeMap::new();
        for installed in self.saved(call).await? {
            let id = installed.registration.id.clone();
            let definition = match self.manager.definition(&id) {
                Ok(d) if d.installed == installed => d,
                _ => Arc::new(ServerDefinition::new(
                    installed,
                    self.manager.context().clone(),
                    None,
                    None,
                    true,
                )?),
            };
            definitions.insert(id, definition);
        }
        let bindings = call.scope.view.lock().mcp_bindings.clone();
        for installed in self.manager.installed_servers() {
            let d = self.manager.definition(&installed.registration.id)?;
            if !d.saved() {
                definitions.insert(installed.registration.id, d);
            }
        }
        for (id, binding) in bindings.iter() {
            definitions
                .entry(id.clone())
                .or_insert_with(|| binding.connection.spec().definition.clone());
        }
        let query = query.unwrap_or("").trim().to_lowercase();
        let mut servers = vec![];
        for (id, d) in definitions {
            let manifest = &d.installed.manifest;
            let mut labels = d
                .catalog
                .lock()
                .as_ref()
                .map(|tools| {
                    tools
                        .iter()
                        .map(|t| (t.remote_name.clone(), t.description.clone()))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if labels.is_empty() && d.saved() {
                labels = crate::tools::discovery::GlobalToolCatalogStore::new(
                    self.manager.pool().clone(),
                )
                .cached_tool_labels(&d.installed)
                .await?;
            }
            let names = labels
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>();
            let haystack = format!(
                "{id} {} {} {} {}",
                manifest.name,
                manifest.description,
                manifest.tags.join(" "),
                labels
                    .iter()
                    .map(|(name, description)| format!("{name} {description}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            )
            .to_lowercase();
            if !query.is_empty() && !query.split_whitespace().all(|q| haystack.contains(q)) {
                continue;
            }
            servers.push(json!({"server_id":id,"name":manifest.name,"description":manifest.description,"tags":manifest.tags,"revision":d.revision,"persisted":d.saved(),"loaded":bindings.contains_key(&id),"loaded_revision":bindings.get(&id).map(|b| b.connection.spec().definition.revision.as_str()),"exposed_tools":self.runtime.exposed_tools(&call.scope,&id),"available_tools":names,"verified_tools":d.verified.lock().keys().cloned().collect::<Vec<_>>()}));
        }
        let total = servers.len();
        let items = servers
            .into_iter()
            .skip(offset)
            .take(limit)
            .collect::<Vec<_>>();
        Ok(
            json!({"servers":items,"offset":offset,"total":total,"has_more":offset.saturating_add(limit)<total}),
        )
    }
}
