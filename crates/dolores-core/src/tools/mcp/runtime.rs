use super::client::McpClient;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Clone, Default)]
pub struct McpSessionRuntime {
    inner: Arc<parking_lot::Mutex<BTreeMap<String, LoadedMcpServer>>>,
}

struct LoadedMcpServer {
    #[allow(dead_code)]
    client: Arc<McpClient>,
    exposed_tools: BTreeSet<String>,
}

impl McpSessionRuntime {
    pub(crate) fn client(&self, server_id: &str) -> Option<Arc<McpClient>> {
        self.inner
            .lock()
            .get(server_id)
            .map(|server| Arc::clone(&server.client))
    }

    pub(crate) fn clients(&self) -> BTreeMap<String, Arc<McpClient>> {
        self.inner
            .lock()
            .iter()
            .map(|(id, server)| (id.clone(), Arc::clone(&server.client)))
            .collect()
    }

    pub(crate) fn activate(
        &self,
        server_id: String,
        client: Arc<McpClient>,
        exposed_tools: BTreeSet<String>,
    ) {
        let mut loaded = self.inner.lock();
        let entry = loaded.entry(server_id).or_insert_with(|| LoadedMcpServer {
            client: Arc::clone(&client),
            exposed_tools: BTreeSet::new(),
        });
        entry.client = client;
        entry.exposed_tools.extend(exposed_tools);
    }

    pub fn loaded_server_ids(&self) -> BTreeSet<String> {
        self.inner.lock().keys().cloned().collect()
    }

    pub fn exposed_tools(&self, server_id: &str) -> BTreeSet<String> {
        self.inner
            .lock()
            .get(server_id)
            .map(|server| server.exposed_tools.clone())
            .unwrap_or_default()
    }

    pub fn loaded_tool_count(&self) -> usize {
        self.inner
            .lock()
            .values()
            .map(|server| server.exposed_tools.len())
            .sum()
    }

    pub fn deactivate(
        &self,
        server_id: &str,
        remote_names: Option<&BTreeSet<String>>,
    ) -> BTreeSet<String> {
        let mut loaded = self.inner.lock();
        let Some(server) = loaded.get_mut(server_id) else {
            return BTreeSet::new();
        };
        let removed = match remote_names {
            None => server.exposed_tools.clone(),
            Some(names) => names.intersection(&server.exposed_tools).cloned().collect(),
        };
        for name in &removed {
            server.exposed_tools.remove(name);
        }
        if remote_names.is_none() || server.exposed_tools.is_empty() {
            loaded.remove(server_id);
        }
        removed
    }
}
