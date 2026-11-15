use super::{Tool, ToolView, runtime::ToolDomain};
use crate::{database::model::AgentKind, storage::SessionStore};
use anyhow::{Result, bail};
use parking_lot::Mutex;
use std::{collections::BTreeSet, sync::Arc};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Authorization {
    revoked: Mutex<BTreeSet<String>>,
}

/// A private mutable view handle whose immutable contents initially belong to the parent.
pub struct Scope {
    pub id: String,
    pub depth: usize,
    pub kind: AgentKind,
    pub(crate) domain: Arc<ToolDomain>,
    pub(crate) view: Mutex<ToolView>,
    pub(crate) session: Option<SessionStore>,
    pub(crate) unavailable: Mutex<std::collections::BTreeMap<String, String>>,
    cancellation: CancellationToken,
    authorization: Vec<Arc<Authorization>>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeRuntimeSnapshot {
    pub scope_id: String,
    pub view_revision: u64,
    pub tools: Vec<VisibleTool>,
    pub runtime: super::runtime::RuntimeSnapshot,
}
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VisibleTool {
    pub name: String,
    pub origin: super::ToolOrigin,
    pub execution: &'static str,
    pub unavailable: Option<String>,
}

impl Scope {
    /// A host-owned scope for background work without an agent session.
    pub fn service(id: impl Into<String>) -> (Arc<Self>, super::ToolRuntimeOwner) {
        let scope = Arc::new(Self::empty(id.into()));
        let owner = super::ToolRuntimeOwner::new(scope.domain.clone());
        (scope, owner)
    }
    pub(crate) fn root(session: SessionStore, tools: Vec<Arc<Tool>>) -> Result<Arc<Self>> {
        let domain = ToolDomain::new();
        domain.register(&tools)?;
        let mut view = ToolView::default();
        view.register_batch(tools)?;
        Ok(Arc::new(Self {
            id: session.session_id().into(),
            depth: 0,
            kind: AgentKind::Main,
            cancellation: domain.cancellation.child_token(),
            domain,
            view: Mutex::new(view),
            session: Some(session),
            unavailable: Mutex::new(Default::default()),
            authorization: vec![Arc::new(Authorization::default())],
        }))
    }
    pub(crate) fn detached() -> Arc<Self> {
        Arc::new(Self::empty(String::new()))
    }
    fn empty(id: String) -> Self {
        let domain = ToolDomain::new();
        Self {
            id,
            depth: 0,
            kind: AgentKind::Main,
            cancellation: domain.cancellation.child_token(),
            domain,
            view: Mutex::new(ToolView::default()),
            session: None,
            unavailable: Mutex::new(Default::default()),
            authorization: vec![Arc::new(Authorization::default())],
        }
    }
    pub fn fork(
        &self,
        session: SessionStore,
        kind: AgentKind,
        exclude: &[&str],
    ) -> Result<Arc<Self>> {
        self.domain.while_open(|| {
            if self.is_cancelled() {
                bail!("parent scope is cancelled");
            }
            let mut authorization = self.authorization.clone();
            authorization.push(Arc::new(Authorization::default()));
            let mut view = self.view.lock().clone();
            for name in exclude {
                view.remove(name);
            }
            Ok(Arc::new(Self {
                id: session.session_id().into(),
                depth: self.depth + 1,
                kind,
                domain: self.domain.clone(),
                view: Mutex::new(view),
                session: Some(session),
                unavailable: Mutex::new(Default::default()),
                cancellation: self.cancellation.child_token(),
                authorization,
            }))
        })
    }
    pub fn session(&self) -> Result<&SessionStore> {
        self.session
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("scope session is unavailable"))
    }
    pub(crate) fn lifetime_token(&self) -> CancellationToken {
        self.cancellation.clone()
    }
    pub fn cancel(&self) {
        self.cancellation.cancel();
        // Frozen requests and supervised workers retain their own bindings.
        // Closed scopes do not pin dynamically loaded connections forever.
        *self.view.lock() = ToolView::default();
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancellation.is_cancelled()
    }
    pub(crate) async fn cancelled(&self) {
        self.cancellation.cancelled().await
    }
    pub fn revoke(&self, name: &str) {
        self.domain.authorization_change(|| {
            self.authorization
                .last()
                .expect("scope authority")
                .revoked
                .lock()
                .insert(name.into());
        });
        self.notify_changed();
    }
    pub(crate) fn check_authorized(&self, name: &str) -> Result<()> {
        if self
            .authorization
            .iter()
            .any(|authority| authority.revoked.lock().contains(name))
        {
            return Err(super::RuntimeError::Revoked(name.into()).into());
        }
        Ok(())
    }
    pub fn tools(&self) -> Vec<Arc<Tool>> {
        self.view
            .lock()
            .iter()
            .map(|(_, tool)| tool.clone())
            .collect()
    }
    pub fn snapshots(&self) -> Vec<super::ToolPresentationSnapshot> {
        self.view.lock().presentation_snapshots()
    }
    pub fn runtime_state(&self) -> super::runtime::RuntimeSnapshot {
        self.domain.snapshot()
    }
    pub fn inspect(&self) -> ScopeRuntimeSnapshot {
        let view = self.view.lock();
        let unavailable = self.unavailable.lock();
        let revision = view.revision;
        let tools = view
            .iter()
            .map(|(name, tool)| VisibleTool {
                name: name.into(),
                origin: tool.origin(),
                execution: match tool.implementation {
                    super::Implementation::Client { .. } => "client",
                    super::Implementation::Provider(_) => "provider",
                },
                unavailable: self
                    .check_authorized(name)
                    .err()
                    .map(|error| error.to_string())
                    .or_else(|| unavailable.get(name).cloned())
                    .or_else(|| {
                        (!tool.metadata.available).then(|| "tool dependencies unavailable".into())
                    }),
            })
            .collect();
        drop(unavailable);
        drop(view);
        ScopeRuntimeSnapshot {
            scope_id: self.id.clone(),
            view_revision: revision,
            tools,
            runtime: self.domain.snapshot(),
        }
    }
    pub(crate) fn notify_changed(&self) {
        self.domain.changed(Some(self.id.clone()));
    }
}
