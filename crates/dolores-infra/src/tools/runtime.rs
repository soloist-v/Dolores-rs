//! Root ownership, atomic admission, canonical identity and detached work.
use super::{
    Invocation, Tool, ToolOutput,
    resource::{ManagedResource, ResourceSnapshot},
};
use anyhow::{Result, anyhow, bail};
use futures_util::FutureExt;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    panic::AssertUnwindSafe,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::{
    sync::{Notify, Semaphore, watch},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkSnapshot {
    pub invocation_id: String,
    pub request_id: String,
    pub scope_id: String,
    pub run_id: String,
    pub tool_call_id: String,
    pub tool_name: String,
    pub phase: String,
    pub resources: Vec<(String, u64)>,
    pub admitted_at: chrono::DateTime<chrono::Utc>,
    pub started_at: Option<chrono::DateTime<chrono::Utc>>,
    pub settled_at: Option<chrono::DateTime<chrono::Utc>>,
}
#[derive(Clone, Debug, Serialize)]
pub struct ShutdownReport {
    pub runtime_id: String,
    pub complete: bool,
    pub errors: Vec<String>,
    pub active_work: usize,
}
#[derive(Clone, Debug, Serialize)]
pub struct RuntimeSnapshot {
    pub runtime_id: String,
    pub phase: String,
    pub revision: u64,
    pub active: Vec<WorkSnapshot>,
    pub recent: Vec<WorkSnapshot>,
    pub resources: Vec<ResourceSnapshot>,
    pub shutdown: Option<ShutdownReport>,
}
struct State {
    phase: String,
    tools: BTreeMap<String, std::sync::Weak<Tool>>,
    identities: BTreeMap<String, std::sync::Weak<Tool>>,
    resources: BTreeMap<String, Arc<dyn ManagedResource>>,
    active: BTreeMap<String, WorkSnapshot>,
    recent: VecDeque<WorkSnapshot>,
    incomplete: Option<ShutdownReport>,
}
pub struct ToolDomain {
    pub(crate) identity: dolores_core::agent::ToolDomainIdentity,
    pub id: String,
    revision: AtomicU64,
    state: parking_lot::Mutex<State>,
    idle: Notify,
    pub(crate) cancellation: CancellationToken,
    pub(crate) io: Arc<Semaphore>,
    pub(crate) coordination: Arc<tokio::sync::RwLock<()>>,
    shutdown: watch::Sender<Option<ShutdownReport>>,
}

pub struct ToolRuntimeOwner {
    domain: Arc<ToolDomain>,
}
impl ToolRuntimeOwner {
    pub(crate) fn new(domain: Arc<ToolDomain>) -> Self {
        Self { domain }
    }
    pub async fn shutdown(&self, deadline: Instant) -> ShutdownReport {
        self.domain.shutdown(deadline).await
    }
}
impl Drop for ToolRuntimeOwner {
    fn drop(&mut self) {
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let domain = self.domain.clone();
            runtime.spawn(async move {
                domain
                    .shutdown(Instant::now() + std::time::Duration::from_secs(5))
                    .await;
            });
        }
    }
}

pub(crate) struct WorkTicket {
    domain: Arc<ToolDomain>,
    id: String,
}
impl Drop for WorkTicket {
    fn drop(&mut self) {
        let mut state = self.domain.state.lock();
        if let Some(mut record) = state.active.remove(&self.id) {
            record.settled_at.get_or_insert_with(chrono::Utc::now);
            if record.phase == "running" || record.phase == "waiting" {
                record.phase = "settled".into();
            }
            state.recent.push_back(record);
            if state.recent.len() > 256 {
                state.recent.pop_front();
            }
        }
        drop(state);
        self.domain.idle.notify_waiters();
        self.domain.changed(None);
    }
}

impl ToolDomain {
    pub(crate) fn new() -> Arc<Self> {
        let (shutdown, _) = watch::channel(None);
        Arc::new(Self {
            identity: Default::default(),
            id: uuid::Uuid::now_v7().to_string(),
            revision: AtomicU64::new(0),
            state: parking_lot::Mutex::new(State {
                phase: "open".into(),
                tools: BTreeMap::new(),
                identities: BTreeMap::new(),
                resources: BTreeMap::new(),
                active: BTreeMap::new(),
                recent: VecDeque::new(),
                incomplete: None,
            }),
            idle: Notify::new(),
            cancellation: CancellationToken::new(),
            io: Arc::new(Semaphore::new(16)),
            coordination: Arc::new(tokio::sync::RwLock::new(())),
            shutdown,
        })
    }
    pub(crate) fn changed(&self, scope_id: Option<String>) {
        let revision = self.revision.fetch_add(1, Ordering::SeqCst) + 1;
        crate::events::notify::service_notify(
            crate::events::notify::ServiceNotification::DataChanged(
                crate::events::event::DataChangedEvent::ToolRuntime {
                    runtime_id: self.id.clone(),
                    scope_id,
                    revision,
                },
            ),
        );
    }
    pub(crate) fn register(self: &Arc<Self>, tools: &[Arc<Tool>]) -> Result<()> {
        let mut state = self.state.lock();
        if state.phase != "open" {
            return Err(super::RuntimeError::Draining.into());
        }
        state.tools.retain(|_, tool| tool.strong_count() > 0);
        state.identities.retain(|_, tool| tool.strong_count() > 0);
        let mut names = BTreeMap::<String, std::sync::Weak<Tool>>::new();
        let mut identities = BTreeMap::<String, std::sync::Weak<Tool>>::new();
        let mut resources = state.resources.clone();
        for tool in tools {
            let id = serde_json::to_string(&tool.origin())?;
            if let Some(existing) = state.identities.get(&id).or_else(|| identities.get(&id)).and_then(std::sync::Weak::upgrade)
                && !Arc::ptr_eq(&existing, tool)
            {
                bail!(
                    "tool identity already belongs to another object: {}",
                    tool.name()
                );
            }
            identities.insert(id, Arc::downgrade(tool));
            for name in std::iter::once(tool.name()).chain(tool.aliases().iter().copied()) {
                if name.trim().is_empty() {
                    bail!("tool name must not be empty");
                }
                if let Some(existing) = state.tools.get(name).or_else(|| names.get(name)).and_then(std::sync::Weak::upgrade)
                    && !Arc::ptr_eq(&existing, tool)
                {
                    bail!("tool name or alias collision: {name}");
                }
                names.insert(name.to_owned(), Arc::downgrade(tool));
            }
            for resource in &tool.resources {
                if let Some(existing) = resources.get(resource.id())
                    && !Arc::ptr_eq(existing, resource)
                {
                    bail!(
                        "resource identity already belongs to another object: {}",
                        resource.id()
                    );
                }
                resources.insert(resource.id().to_string(), resource.clone());
            }
        }
        if state.identities.len()
            + identities
                .keys()
                .filter(|id| !state.identities.contains_key(*id))
                .count()
            > 256
        {
            bail!("root tool capacity exceeded");
        }
        for resource in resources.values() {
            resource.bind_lifetime(&self.identity, &self.cancellation)?;
        }
        state.tools.extend(names);
        state.identities.extend(identities);
        state.resources = resources;
        for resource in state.resources.values() {
            let weak = Arc::downgrade(self);
            resource.set_notifier(Arc::new(move || {
                if let Some(domain) = weak.upgrade() {
                    domain.changed(None);
                }
            }));
        }
        Ok(())
    }
    pub(crate) fn while_open<T>(&self, action: impl FnOnce() -> Result<T>) -> Result<T> {
        let state = self.state.lock();
        if state.phase != "open" {
            return Err(super::RuntimeError::Draining.into());
        }
        action()
    }
    pub(crate) fn check_open(&self) -> Result<()> {
        if self.state.lock().phase == "open" {
            Ok(())
        } else {
            return Err(super::RuntimeError::Draining.into());
        }
    }
    pub(crate) fn register_resource(
        self: &Arc<Self>,
        resource: Arc<dyn ManagedResource>,
    ) -> Result<()> {
        let mut state = self.state.lock();
        if state.phase != "open" {
            return Err(super::RuntimeError::Draining.into());
        }
        if let Some(existing) = state.resources.get(resource.id())
            && !Arc::ptr_eq(existing, &resource)
        {
            bail!("resource identity collision: {}", resource.id());
        }
        resource.bind_lifetime(&self.identity, &self.cancellation)?;
        let weak = Arc::downgrade(self);
        resource.set_notifier(Arc::new(move || {
            if let Some(domain) = weak.upgrade() {
                domain.changed(None);
            }
        }));
        state.resources.insert(resource.id().into(), resource);
        Ok(())
    }
    pub(crate) fn authorization_change<T>(&self, change: impl FnOnce() -> T) -> T {
        let _gate = self.state.lock();
        change()
    }
    pub(crate) fn retire_mcp_tools(&self, server: &str) {
        let mut state = self.state.lock();
        let retain = |tool: &std::sync::Weak<Tool>| tool.upgrade().is_some_and(|t| !matches!(t.origin(), super::ToolOrigin::Mcp {server_id, ..} if server_id == server));
        state.tools.retain(|_, tool| retain(tool));
        state.identities.retain(|_, tool| retain(tool));
    }
    pub(crate) fn forget_closed_resource(&self, id: &str) {
        let mut state = self.state.lock();
        if state.resources.get(id).is_some_and(|resource| {
            let snapshot = resource.snapshot();
            snapshot.phase == "closed" && snapshot.error.is_none()
        }) {
            state.resources.remove(id);
        }
    }
    pub(crate) fn admit(self: &Arc<Self>, call: &Invocation) -> Result<WorkTicket> {
        if !Arc::ptr_eq(self, &call.scope.domain) {
            bail!("invocation belongs to a different runtime")
        }
        let mut state = self.state.lock();
        if state.phase != "open" || call.scope.is_cancelled() {
            bail!("tool runtime or scope is stopping");
        }
        if let Some(admission) = &call.admission {
            admission.admit()?;
        }
        call.scope.check_authorized(&call.tool_name)?;
        let id = call.invocation_id.clone();
        if state.active.contains_key(&id) {
            bail!("invocation identity already active")
        }
        state.active.insert(
            id.clone(),
            WorkSnapshot {
                invocation_id: id.clone(),
                request_id: call.request_id.clone(),
                scope_id: call.agent_id.clone(),
                run_id: call.run_id.clone(),
                tool_call_id: call.tool_call_id.clone(),
                tool_name: call.tool_name.clone(),
                phase: "waiting".into(),
                resources: vec![],
                admitted_at: chrono::Utc::now(),
                started_at: None,
                settled_at: None,
            },
        );
        self.changed(Some(call.agent_id.clone()));
        Ok(WorkTicket {
            domain: self.clone(),
            id,
        })
    }
    pub(crate) fn begin(&self, ticket: &WorkTicket, call: &Invocation) -> Result<()> {
        self.begin_authorized(ticket, call, std::iter::empty())
    }
    pub(crate) fn begin_authorized<'a>(
        &self,
        ticket: &WorkTicket,
        call: &Invocation,
        capabilities: impl Iterator<Item = &'a str>,
    ) -> Result<()> {
        let mut state = self.state.lock();
        if state.phase != "open"
            || call.scope.is_cancelled()
            || call
                .stop_requested
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
        {
            return Err(super::RuntimeError::Cancelled.into());
        }
        if let Some(admission) = &call.admission {
            admission.admit()?;
        }
        call.scope.check_authorized(&call.tool_name)?;
        for name in capabilities {
            call.scope.check_authorized(name)?;
        }
        let record = state
            .active
            .get_mut(&ticket.id)
            .ok_or_else(|| anyhow!("invocation no longer registered"))?;
        record.phase = "running".into();
        record.started_at = Some(chrono::Utc::now());
        record.resources = call.generations();
        self.changed(Some(call.agent_id.clone()));
        Ok(())
    }
    pub(crate) fn progress(&self, id: &str, stage: &str) {
        if let Some(work) = self.state.lock().active.get_mut(id) {
            work.phase = stage.chars().take(128).collect();
        }
        self.changed(None);
    }
    pub fn snapshot(&self) -> RuntimeSnapshot {
        let state = self.state.lock();
        RuntimeSnapshot {
            runtime_id: self.id.clone(),
            revision: self.revision.load(Ordering::SeqCst),
            phase: state.phase.clone(),
            active: state.active.values().cloned().collect(),
            recent: state.recent.iter().cloned().collect(),
            resources: state
                .resources
                .values()
                .map(|resource| resource.snapshot())
                .collect(),
            shutdown: self
                .shutdown
                .borrow()
                .clone()
                .or_else(|| state.incomplete.clone()),
        }
    }
    pub(crate) fn work(&self, id: &str) -> Option<WorkSnapshot> {
        let state = self.state.lock();
        state
            .active
            .get(id)
            .or_else(|| {
                state
                    .recent
                    .iter()
                    .find(|record| record.invocation_id == id)
            })
            .cloned()
    }
    async fn shutdown(self: &Arc<Self>, deadline: Instant) -> ShutdownReport {
        let start = {
            let mut state = self.state.lock();
            if state.phase == "open" {
                state.phase = "draining".into();
                for resource in state.resources.values() {
                    resource.stop_admission();
                }
                self.cancellation.cancel();
                true
            } else {
                false
            }
        };
        if start {
            self.changed(None);
            let domain = self.clone();
            tokio::spawn(async move {
                loop {
                    let idle = domain.idle.notified();
                    tokio::pin!(idle);
                    idle.as_mut().enable();
                    if domain.state.lock().active.is_empty() {
                        break;
                    }
                    idle.await;
                }
                let resources = domain
                    .state
                    .lock()
                    .resources
                    .values()
                    .cloned()
                    .collect::<Vec<_>>();
                let results = futures_util::future::join_all(
                    resources
                        .into_iter()
                        .map(|resource| resource.close(deadline)),
                )
                .await;
                let errors = results
                    .into_iter()
                    .filter_map(Result::err)
                    .map(|error| error.to_string())
                    .collect::<Vec<_>>();
                let report = ShutdownReport {
                    runtime_id: domain.id.clone(),
                    complete: errors.is_empty(),
                    errors,
                    active_work: 0,
                };
                {
                    let mut state = domain.state.lock();
                    // Successful cleanup releases specifications and their
                    // owned files too. Failed resources stay inspectable.
                    state.resources.retain(|_, resource| {
                        let snapshot = resource.snapshot();
                        snapshot.phase != "closed" || snapshot.error.is_some()
                    });
                    state.phase = "closed".into();
                }
                domain.shutdown.send_replace(Some(report));
                domain.changed(None);
            });
        }
        let mut done = self.shutdown.subscribe();
        let wait = async {
            loop {
                if let Some(report) = done.borrow().clone() {
                    return report;
                }
                if done.changed().await.is_err() {
                    break;
                }
            }
            unreachable!("root owns shutdown sender")
        };
        match tokio::time::timeout_at(deadline, wait).await {
            Ok(report) => report,
            Err(_) => {
                let mut state = self.state.lock();
                if state.phase != "closed" {
                    state.phase = "quarantined".into();
                }
                {
                    let report = ShutdownReport {
                        runtime_id: self.id.clone(),
                        complete: false,
                        errors: vec!["shutdown deadline elapsed; supervised work remains".into()],
                        active_work: state.active.len(),
                    };
                    state.incomplete = Some(report.clone());
                    self.changed(None);
                    report
                }
            }
        }
    }
    pub(crate) async fn dispatch(
        self: &Arc<Self>,
        tool: Arc<Tool>,
        mut call: Invocation,
        args: serde_json::Value,
    ) -> Result<ToolOutput> {
        let ticket = self.admit(&call)?;
        let domain = self.clone();
        let scope = call.scope.clone();
        let observer_cancel = call.stop_requested.clone().unwrap_or_default();
        let call_cancel = observer_cancel.child_token();
        call.stop_requested = Some(call_cancel.clone());
        let deadline = tool
            .policy()
            .timeout
            .map(|duration| Instant::now() + duration);
        // The worker owns its ticket. Dropping the caller cannot detach work from supervision.
        let (reply, receiver) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let relay_cancel = call_cancel.clone();
            let relay = tokio::spawn(async move {
                let expires = async {
                    match deadline {
                        Some(deadline) => tokio::time::sleep_until(deadline).await,
                        None => std::future::pending::<()>().await,
                    }
                };
                tokio::select! {
                    _ = scope.cancelled() => {},
                    _ = observer_cancel.cancelled() => {},
                    _ = relay_cancel.cancelled() => return,
                    _ = expires => {},
                }
                relay_cancel.cancel();
            });
            let execution = async {
                let policy = tool.policy();
                let waiting = async {
                    let mut leases = Vec::new();
                    let mut resources = tool.resources.clone();
                    resources.sort_by(|a, b| a.id().cmp(b.id()));
                    resources.dedup_by(|a, b| a.id() == b.id());
                    for resource in resources {
                        leases.push(resource.acquire_erased().await?);
                    }
                    let io = if policy.orchestration {
                        None
                    } else {
                        Some(domain.io.clone().acquire_owned().await?)
                    };
                    // Unknown conflicts conservatively serialize; read-only audited tools share the gate.
                    let read;
                    let write;
                    if policy.orchestration {
                        read = None;
                        write = None;
                    } else if policy.parallel_safe {
                        read = Some(domain.coordination.clone().read_owned().await);
                        write = None;
                    } else {
                        read = None;
                        write = Some(domain.coordination.clone().write_owned().await);
                    }
                    Ok::<_, anyhow::Error>((leases, io, read, write))
                };
                let cancel = call.stop_requested.clone().unwrap_or_default();
                let (leases, _io, _read, _write) = tokio::select! {
                    _ = cancel.cancelled() => bail!("invocation cancelled while waiting"),
                    _ = call.scope.cancelled() => bail!("scope cancelled while waiting"),
                    acquired = waiting => acquired?,
                };
                call.leases = Arc::new(leases);
                loop {
                    if let Some(admission) = &call.admission {
                        admission.wait_for_admission().await?;
                    }
                    match domain.begin(&ticket, &call) {
                        Err(error)
                            if error
                                .downcast_ref::<dolores_core::agent::RuntimeError>()
                                .is_some_and(|error| error.kind == "input_pending") =>
                        {
                            continue;
                        }
                        other => {
                            other?;
                            break;
                        }
                    }
                }
                tool.execute(args, &call).await.map_err(anyhow::Error::from)
            };
            let result = match AssertUnwindSafe(execution).catch_unwind().await {
                Ok(result) => result,
                Err(_) => Err(super::ToolError::OutcomeUnknown(
                    "tool worker panicked after admission".into(),
                )
                .into()),
            };
            relay.abort();
            let _ = relay.await;
            let unknown = result.as_ref().err().is_some_and(|error| {
                matches!(
                    error.downcast_ref::<super::ToolError>(),
                    Some(super::ToolError::OutcomeUnknown(_))
                )
            });
            let work = {
                let mut state = domain.state.lock();
                // The worker has returned; uncertainty concerns its external
                // effects, not unfinished local execution. Persist that fact
                // and let the run stop without replay, rather than permanently
                // closing admission for this agent and every descendant.
                // Only root shutdown changes the domain's lifecycle phase.
                let record = state
                    .active
                    .get_mut(&ticket.id)
                    .expect("worker owns ticket");
                record.phase = if unknown {
                    "external_outcome_unknown"
                } else if result.is_ok() {
                    "succeeded"
                } else {
                    "failed"
                }
                .into();
                record.settled_at = Some(chrono::Utc::now());
                record.clone()
            };
            if let Some(session) = &call.scope.session {
                let record = crate::database::model::ToolInvocationData {
                    runtime_id: domain.id.clone(),
                    origin: tool.origin(),
                    work,
                    outcome: result
                        .as_ref()
                        .map(Clone::clone)
                        .map_err(|error| format!("{error:#}")),
                };
                // Persist before releasing the ticket, even when the observer has gone away.
                loop {
                    match record.save(session.conversation_pool()).await {
                        Ok(()) => break,
                        Err(error) => {
                            domain.progress(&ticket.id, "persistence_failed");
                            crate::error!(
                                "tool invocation {} persistence failed; retaining settlement responsibility: {error:#}",
                                ticket.id
                            );
                            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                        }
                    }
                }
                crate::events::notify::service_notify(
                    crate::events::notify::ServiceNotification::DataChanged(
                        crate::events::event::DataChangedEvent::ToolInvocation {
                            session_id: call.agent_id.clone(),
                            run_id: call.run_id.clone(),
                            invocation_id: call.invocation_id.clone(),
                        },
                    ),
                );
            }

            drop(call);
            drop(ticket);
            let _ = reply.send(result);
        });
        // The worker owns cancellation propagation as well as execution. Losing
        // this waiter cannot lose either responsibility.
        receiver
            .await
            .map_err(|_| anyhow!("supervised worker reply lost during drain"))?
    }
}
