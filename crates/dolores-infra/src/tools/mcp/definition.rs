//! Immutable connection specifications. Durability is independent of identity.
use crate::{
    config::ConfigTemplateContext,
    database::model::{InstalledMcpServer, McpServerCredential},
};
use anyhow::Result;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub(crate) struct DraftHome {
    pub path: PathBuf,
    pub retained: AtomicBool,
}
impl Drop for DraftHome {
    fn drop(&mut self) {
        if !self.retained.load(Ordering::Acquire) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}
#[derive(Clone, Debug, Serialize, serde::Deserialize)]
pub(crate) struct ToolVerification {
    pub invocation_id: String,
    pub agent_id: String,
    pub run_id: String,
    pub verified_at: String,
}
pub(crate) struct ServerDefinition {
    pub installed: InstalledMcpServer,
    pub context: ConfigTemplateContext,
    pub revision: String,
    pub credential: Option<McpServerCredential>,
    pub home: Option<Arc<DraftHome>>,
    pub persisted: AtomicBool,
    pub catalog: parking_lot::Mutex<Option<Vec<crate::database::model::GlobalToolCatalogData>>>,
    pub verified: parking_lot::Mutex<BTreeMap<String, ToolVerification>>,
}
impl ServerDefinition {
    pub fn new(
        installed: InstalledMcpServer,
        context: ConfigTemplateContext,
        credential: Option<McpServerCredential>,
        home: Option<Arc<DraftHome>>,
        persisted: bool,
    ) -> Result<Self> {
        installed.manifest.validate()?;
        anyhow::ensure!(
            installed.manifest.id == installed.registration.id,
            "MCP definition identity mismatch"
        );
        // Pin the actual inline credential without exposing it in listings.
        let secret = credential
            .as_ref()
            .map(|c| blake3::hash(c.bearer_token.as_bytes()).to_hex().to_string());
        let revision = blake3::hash(&serde_json::to_vec(
            &serde_json::json!({"definition":installed,"credential":secret}),
        )?)
        .to_hex()
        .to_string();
        Ok(Self {
            installed,
            context,
            credential,
            revision,
            home,
            persisted: AtomicBool::new(persisted),
            catalog: Default::default(),
            verified: Default::default(),
        })
    }
    pub fn record_success(&self, name: &str, call: &crate::tools::Invocation) {
        self.verified.lock().insert(
            name.into(),
            ToolVerification {
                invocation_id: call.invocation_id.clone(),
                agent_id: call.agent_id.clone(),
                run_id: call.run_id.clone(),
                verified_at: chrono::Utc::now().to_rfc3339(),
            },
        );
    }
    pub fn saved(&self) -> bool {
        self.persisted.load(Ordering::Acquire)
    }
}
