use super::{DiscoveredMcpServer, McpManager, manager::McpConnectionSpec};
use crate::tools::{Invocation, Scope, ToolOrigin, resource::ResourceHandle};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};

type DiscoveryResult = Result<Arc<DiscoveredMcpServer>, String>;
struct Entry {
    result: watch::Sender<Option<DiscoveryResult>>,
    connection: ResourceHandle<McpConnectionSpec>,
    permit: parking_lot::Mutex<Option<OwnedSemaphorePermit>>,
}
/// One pool per root tree. Views, unlike connections, belong to each Scope.
#[derive(Clone)]
pub struct McpRuntime {
    entries: Arc<parking_lot::Mutex<BTreeMap<String, Arc<Entry>>>>,
    capacity: Arc<Semaphore>,
}
impl Default for McpRuntime {
    fn default() -> Self {
        Self {
            entries: Arc::default(),
            capacity: Arc::new(Semaphore::new(5)),
        }
    }
}
impl McpRuntime {
    pub(crate) async fn load(
        &self,
        manager: &McpManager,
        id: &str,
        call: &Invocation,
    ) -> anyhow::Result<Arc<DiscoveredMcpServer>> {
        if !call.scope.discovery_permissions.contains(id) {
            anyhow::bail!("MCP discovery permission denied: {id}");
        }
        let entry = {
            let mut entries = self.entries.lock();
            if let Some(entry) = entries.get(id) {
                entry.clone()
            } else {
                // Reserve before any external allocation, including concurrent starts.
                let permit = self.capacity.clone().try_acquire_owned().map_err(|_| anyhow::anyhow!("root MCP connection capacity reached; unloading a view does not close shared resources"))?;
                let connection = manager.connection(id)?;
                call.scope.domain.register_resource(connection.managed())?;
                let mut construction = call.clone();
                construction.invocation_id = uuid::Uuid::now_v7().to_string();
                let ticket = call.scope.domain.admit(&construction)?;
                let (result, _) = watch::channel(None);
                let entry = Arc::new(Entry {
                    result,
                    connection,
                    permit: parking_lot::Mutex::new(Some(permit)),
                });
                entries.insert(id.into(), entry.clone());
                let pending = entry.clone();
                let manager = manager.clone();
                let id = id.to_owned();
                tokio::spawn(async move {
                    use futures_util::FutureExt;
                    let result = std::panic::AssertUnwindSafe(
                        manager.discover_handle(&id, pending.connection.clone()),
                    )
                    .catch_unwind()
                    .await;
                    let result = match result {
                        Ok(result) => result.map(Arc::new).map_err(|error| format!("{error:#}")),
                        Err(_) => Err("MCP declaration construction panicked".into()),
                    };
                    if result.is_err() {
                        let _ = pending
                            .connection
                            .managed()
                            .close(tokio::time::Instant::now() + std::time::Duration::from_secs(5))
                            .await;
                        pending.permit.lock().take();
                    }
                    pending.result.send_replace(Some(result));
                    drop(ticket);
                });
                entry
            }
        };
        let mut result = entry.result.subscribe();
        loop {
            if let Some(result) = result.borrow().clone() {
                return result.map_err(anyhow::Error::msg);
            }
            result.changed().await.map_err(|_| {
                anyhow::anyhow!("MCP declaration construction stopped without result")
            })?;
        }
    }
    pub(crate) fn connections(
        &self,
        scope: &Scope,
    ) -> BTreeMap<String, ResourceHandle<McpConnectionSpec>> {
        let active = scope.view.lock().servers.clone();
        self.entries
            .lock()
            .iter()
            .filter(|(id, _)| active.contains(*id))
            .map(|(id, entry)| (id.clone(), entry.connection.clone()))
            .collect()
    }
    pub fn loaded_server_ids(&self, scope: &Scope) -> BTreeSet<String> {
        scope.view.lock().servers.as_ref().clone()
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
