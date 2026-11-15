//! A root tree interns connections; views and frozen requests own use pins.
use super::{DiscoveredMcpServer, McpManager, manager::McpConnectionSpec};
use crate::tools::{Invocation, Scope, ToolOrigin, resource::ResourceHandle, runtime::ToolDomain};
use anyhow::{Result, bail};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Weak},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};

type DiscoveryResult = std::result::Result<Arc<DiscoveredMcpServer>, String>;
struct Entry {
    result: watch::Sender<Option<DiscoveryResult>>,
    resource_id: String,
    closed: watch::Sender<Option<std::result::Result<(), String>>>,
    binding: Weak<McpBinding>,
    quarantine: parking_lot::Mutex<Option<OwnedSemaphorePermit>>,
}
struct Inner {
    entries: parking_lot::Mutex<BTreeMap<String, Arc<Entry>>>,
    capacity: Arc<Semaphore>,
}
pub(crate) struct McpBinding {
    pub connection: ResourceHandle<McpConnectionSpec>,
    inner: Weak<Inner>,
    domain: Weak<ToolDomain>,
    permit: Option<OwnedSemaphorePermit>,
}
impl std::ops::Deref for McpBinding {
    type Target = ResourceHandle<McpConnectionSpec>;
    fn deref(&self) -> &Self::Target {
        &self.connection
    }
}
impl Drop for McpBinding {
    fn drop(&mut self) {
        let Some(inner) = self.inner.upgrade() else {
            return;
        };
        let id = self
            .connection
            .spec()
            .definition
            .installed
            .registration
            .id
            .clone();
        let connection = self.connection.clone();
        let domain = self.domain.clone();
        let permit = self.permit.take();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let entry = inner
                    .entries
                    .lock()
                    .get(&id)
                    .filter(|e| e.resource_id == connection.id())
                    .cloned();
                let closed = connection
                    .managed()
                    .close(tokio::time::Instant::now() + std::time::Duration::from_secs(5))
                    .await
                    .map_err(|e| format!("{e:#}"));
                if closed.is_ok() {
                    if let Some(domain) = domain.upgrade() {
                        domain.forget_closed_resource(connection.id());
                        if entry.is_some() {
                            domain.retire_mcp_tools(&id);
                        }
                    }
                    if let Some(entry) = &entry {
                        let mut entries = inner.entries.lock();
                        if entries.get(&id).is_some_and(|e| Arc::ptr_eq(e, entry)) {
                            entries.remove(&id);
                        }
                    }
                    drop(permit);
                } else {
                    if let Some(entry) = &entry {
                        *entry.quarantine.lock() = permit;
                    }
                }
                if let Some(entry) = entry {
                    entry.closed.send_replace(Some(closed));
                }
            });
        }
    }
}
pub(crate) struct LoadedServer {
    pub server: Arc<DiscoveredMcpServer>,
    pub binding: Arc<McpBinding>,
}
impl std::ops::Deref for LoadedServer {
    type Target = DiscoveredMcpServer;
    fn deref(&self) -> &Self::Target {
        &self.server
    }
}
#[derive(Clone)]
pub struct McpRuntime {
    inner: Arc<Inner>,
}
impl Default for McpRuntime {
    fn default() -> Self {
        Self {
            inner: Arc::new(Inner {
                entries: Default::default(),
                capacity: Arc::new(Semaphore::new(5)),
            }),
        }
    }
}
impl McpRuntime {
    pub(crate) fn active_revision(&self, id: &str) -> Option<String> {
        self.inner
            .entries
            .lock()
            .get(id)
            .and_then(|e| e.binding.upgrade())
            .map(|b| b.connection.spec().definition.revision.clone())
    }
    pub(crate) async fn load(
        &self,
        manager: &McpManager,
        id: &str,
        call: &Invocation,
    ) -> Result<LoadedServer> {
        loop {
            let mut retiring = None;
            let selected = {
                let mut entries = self.inner.entries.lock();
                if let Some(entry) = entries.get(id) {
                    if let Some(binding) = entry.binding.upgrade() {
                        Some((entry.clone(), binding))
                    } else {
                        retiring = Some(entry.closed.subscribe());
                        None
                    }
                } else {
                    let permit = self.inner.capacity.clone().try_acquire_owned().map_err(|_| anyhow::anyhow!("root MCP connection capacity reached; unload unused services before loading more"))?;
                    let connection = manager.connection(id)?;
                    call.scope.domain.register_resource(connection.managed())?;
                    let binding = Arc::new(McpBinding {
                        connection,
                        inner: Arc::downgrade(&self.inner),
                        domain: Arc::downgrade(&call.scope.domain),
                        permit: Some(permit),
                    });
                    let mut construction = call.clone();
                    construction.invocation_id = uuid::Uuid::now_v7().to_string();
                    let ticket = call.scope.domain.admit(&construction)?;
                    let (result, _) = watch::channel(None);
                    let (closed, _) = watch::channel(None);
                    let entry = Arc::new(Entry {
                        resource_id: binding.connection.id().into(),
                        result,
                        closed,
                        binding: Arc::downgrade(&binding),
                        quarantine: Default::default(),
                    });
                    entries.insert(id.into(), entry.clone());
                    let pending = entry.clone();
                    let pinned = binding.clone();
                    let manager = manager.clone();
                    let id = id.to_owned();
                    tokio::spawn(async move {
                        use futures_util::FutureExt;
                        let result = std::panic::AssertUnwindSafe(
                            manager.discover_handle(&id, pinned.connection.clone()),
                        )
                        .catch_unwind()
                        .await;
                        let result = match result {
                            Ok(result) => result.map(Arc::new).map_err(|e| format!("{e:#}")),
                            Err(_) => Err("MCP discovery panicked".into()),
                        };
                        pending.result.send_replace(Some(result));
                        drop(pinned);
                        drop(ticket);
                    });
                    Some((entry, binding))
                }
            };
            if let Some(mut retired) = retiring {
                loop {
                    if let Some(result) = retired.borrow().clone() {
                        result.map_err(anyhow::Error::msg)?;
                        break;
                    }
                    retired
                        .changed()
                        .await
                        .map_err(|_| anyhow::anyhow!("MCP cleanup supervisor lost"))?;
                }
                continue;
            }
            let (entry, binding) = selected.expect("selected or retiring");
            let mut result = entry.result.subscribe();
            loop {
                if let Some(result) = result.borrow().clone() {
                    let server = result.map_err(anyhow::Error::msg)?;
                    let current = manager.definition(id)?;
                    if server.definition.revision != current.revision {
                        bail!(
                            "MCP definition changed while loading; unload previous bindings and retry"
                        );
                    }
                    return Ok(LoadedServer { server, binding });
                }
                result
                    .changed()
                    .await
                    .map_err(|_| anyhow::anyhow!("MCP discovery supervisor lost"))?;
            }
        }
    }
    pub(crate) fn connections(&self, call: &Invocation) -> BTreeMap<String, Arc<McpBinding>> {
        if !call.request_id.is_empty() {
            call.mcp_bindings.as_ref().clone()
        } else {
            call.scope.view.lock().mcp_bindings.as_ref().clone()
        }
    }
    pub fn loaded_server_ids(&self, scope: &Scope) -> BTreeSet<String> {
        scope.view.lock().mcp_bindings.keys().cloned().collect()
    }
    pub fn exposed_tools(&self, scope: &Scope, id: &str) -> BTreeSet<String> {
        scope
            .tools()
            .iter()
            .filter_map(|tool| match tool.origin() {
                ToolOrigin::Mcp {
                    server_id,
                    remote_tool_name,
                } if server_id == id => Some(remote_tool_name),
                _ => None,
            })
            .collect()
    }
    pub fn loaded_tool_count(&self, scope: &Scope) -> usize {
        scope
            .tools()
            .iter()
            .filter(|tool| matches!(tool.origin(), ToolOrigin::Mcp { .. }))
            .count()
    }
}
