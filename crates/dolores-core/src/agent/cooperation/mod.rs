//! Task-scoped cooperation. One registry, one context writer per actor, and
//! durable input receipts. Waiting observes ownership; it never owns children.
mod actions;
mod delivery;
mod lifecycle;
mod types;
use super::{
    control::{WeakRunHandle, commit_confirmed},
    journal::{AgentJournal, Fact},
    runtime::{RuntimeRef, WeakAgentHandle},
    *,
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, Mutex, OnceLock, Weak},
};
use tokio::sync::{Mutex as AsyncMutex, Notify, watch};
pub use types::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Open,
    Sealing,
    Closed,
}
struct Node {
    parent: Option<String>,
    title: String,
    task: Option<TaskSummary>,
    lifecycle: AgentLifecycle,
    handle: Option<WeakAgentHandle>,
    journal: Option<Arc<dyn AgentJournal>>,
    factory: Option<Arc<dyn ChildFactory>>,
    serial: Arc<AsyncMutex<()>>,
    close_started: bool,
}
struct TrackedRun {
    agent: String,
    handle: WeakRunHandle,
    bound: bool,
    notice_pending: bool,
    outcome: Option<RunOutcome>,
}
#[derive(Clone)]
enum Reply {
    Spawn(SpawnReceipt),
    Send(SendReceipt),
}
struct Operation {
    fingerprint: String,
    result: watch::Sender<Option<Result<Reply>>>,
}
struct State {
    phase: Phase,
    revision: u64,
    intake: usize,
    operations: usize,
    total_runs: usize,
    total_work: usize,
    total_messages: usize,
    nodes: BTreeMap<String, Node>,
    runs: BTreeMap<String, TrackedRun>,
    commands: HashMap<String, Arc<Operation>>,
    accepted_messages: HashSet<String>,
    draining: bool,
}
pub struct TaskScope {
    id: String,
    root: String,
    root_run: WeakRunHandle,
    runtime: RuntimeRef,
    journal: Arc<dyn AgentJournal>,
    limits: CooperationBindings,
    state: Mutex<State>,
    changed: Notify,
    this: OnceLock<Weak<Self>>,
}
impl TaskScope {
    pub(super) fn new(
        root: AgentHandle,
        run: &RunHandle,
        runtime: RuntimeRef,
        limits: CooperationBindings,
    ) -> Arc<Self> {
        let mut nodes = BTreeMap::new();
        nodes.insert(
            root.id().into(),
            Node {
                parent: None,
                title: limits.title.clone(),
                task: None,
                lifecycle: AgentLifecycle::Open,
                handle: Some(root.downgrade()),
                journal: Some(root.journal()),
                factory: None,
                serial: Arc::new(AsyncMutex::new(())),
                close_started: false,
            },
        );
        let scope = Arc::new(Self {
            id: run.id().into(),
            root: root.id().into(),
            root_run: run.downgrade(),
            runtime,
            journal: root.journal(),
            limits,
            state: Mutex::new(State {
                phase: Phase::Open,
                revision: 0,
                intake: 0,
                operations: 0,
                total_runs: 0,
                total_work: 0,
                total_messages: 0,
                nodes,
                runs: BTreeMap::new(),
                commands: HashMap::new(),
                accepted_messages: HashSet::new(),
                draining: false,
            }),
            changed: Notify::new(),
            this: OnceLock::new(),
        });
        scope.this.set(Arc::downgrade(&scope)).ok();
        if let Some(duration) = scope.limits.max_duration {
            let run = run.downgrade();
            let stop = scope.root_run.upgrade().unwrap().control.stop.clone();
            tokio::spawn(async move {
                tokio::select! {
                    _=tokio::time::sleep(duration)=>{if let Some(run)=run.upgrade(){run.control.choose(EndIntent::Limited("scope_deadline".into()));}},
                    _=stop.cancelled()=>{},
                }
            });
        }
        scope
    }
    fn arc(&self) -> Arc<Self> {
        self.this
            .get()
            .unwrap()
            .upgrade()
            .expect("scope operation retains owner")
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn root_agent_id(&self) -> &str {
        &self.root
    }
    pub fn is_closed(&self) -> bool {
        self.state.lock().unwrap().phase == Phase::Closed
    }
    pub(crate) fn agent_for_run(&self, id: &str) -> Option<String> {
        self.state
            .lock()
            .unwrap()
            .runs
            .get(id)
            .map(|r| r.agent.clone())
    }
    pub fn contains(&self, id: &str) -> bool {
        self.state.lock().unwrap().nodes.contains_key(id)
    }
    /// Host read access does not issue an execution capability or grant send rights.
    pub fn directory(&self, caller: &str) -> AgentPage {
        let s = self.state.lock().unwrap();
        AgentPage {
            scope_id: self.id.clone(),
            self_id: caller.into(),
            revision: s.revision,
            agents: s
                .nodes
                .keys()
                .filter_map(|id| Self::summary(&s, id, caller))
                .collect(),
            next_cursor: None,
        }
    }
    pub(crate) fn notify(&self) {
        self.changed.notify_waiters();
        if let Some(root) = self.root_run.upgrade() {
            root.control.changed.notify_waiters();
        }
    }
    pub(super) async fn record(&self, key: &str, event: ControlEvent) {
        commit_confirmed(
            self.journal.as_ref(),
            &format!("scope:{}:{key}", self.id),
            vec![Fact::Control {
                scope_id: self.id.clone(),
                event,
            }],
        )
        .await;
    }
    pub(crate) fn validate_caller(&self, caller: &WorkContext) -> Result<()> {
        if caller.run_id != caller.control.id
            || caller.control.scope.get().is_none_or(|s| s.id != self.id)
        {
            return Err(RuntimeError::new(
                "scope_mismatch",
                "caller belongs to another task scope",
            ));
        }
        let state = self.state.lock().unwrap();
        if state
            .runs
            .get(&caller.run_id)
            .is_none_or(|r| r.agent != caller.agent_id)
        {
            return Err(RuntimeError::new(
                "forbidden",
                "caller is not an admitted member",
            ));
        }
        Ok(())
    }
    pub(crate) fn allows_work(&self, run: &str) -> bool {
        let s = self.state.lock().unwrap();
        s.phase == Phase::Open
            && s.runs
                .get(run)
                .and_then(|r| s.nodes.get(&r.agent))
                .is_some_and(|n| n.lifecycle == AgentLifecycle::Open)
    }
    pub(crate) fn charge_work(&self) -> Result<()> {
        let mut s = self.state.lock().unwrap();
        if s.total_work >= self.limits.max_work {
            return Err(RuntimeError::new(
                "scope_budget",
                "task scope work budget exhausted",
            ));
        }
        s.total_work += 1;
        Ok(())
    }
    pub(crate) fn reserve_intake(&self) -> Result<IntakeGuard> {
        let mut s = self.state.lock().unwrap();
        if s.phase != Phase::Open {
            return Err(RuntimeError::new(
                "scope_closing",
                "task scope admission is closed",
            ));
        }
        s.intake += 1;
        Ok(IntakeGuard(self.arc()))
    }
    pub(crate) fn note_input(
        &self,
        agent: &str,
        receipt: &InputReceipt,
        message: &rig_core::message::Message,
    ) {
        self.state
            .lock()
            .unwrap()
            .accepted_messages
            .insert(receipt.input_id.clone());
        if receipt.origin.is_user() || matches!(receipt.origin, InputOrigin::Delegation { .. }) {
            let text = match message {
                rig_core::message::Message::User { content } => content
                    .iter()
                    .filter_map(|c| {
                        if let rig_core::message::UserContent::Text(t) = c {
                            Some(t.text.as_str())
                        } else {
                            None
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => String::new(),
            };
            let mut s = self.state.lock().unwrap();
            if let Some(node) = s.nodes.get_mut(agent) {
                if node.title.is_empty() {
                    node.title = text.chars().take(80).collect();
                }
                node.task = Some(TaskSummary {
                    origin: if receipt.origin.is_user() {
                        "user"
                    } else {
                        "delegation"
                    }
                    .into(),
                    message_id: receipt.input_id.clone(),
                    summary: text.chars().take(240).collect(),
                    truncated: text.chars().count() > 240,
                });
            }
            s.revision += 1;
        }
        self.notify();
    }
    pub(super) fn reserve_run(&self, agent: AgentHandle, run: &RunHandle) -> Result<()> {
        let mut s = self.state.lock().unwrap();
        if s.phase != Phase::Open
            || s.nodes
                .get(agent.id())
                .is_none_or(|n| n.lifecycle != AgentLifecycle::Open)
        {
            return Err(RuntimeError::new(
                "scope_closing",
                "run admission is closed",
            ));
        }
        if s.total_runs >= self.limits.max_runs {
            return Err(RuntimeError::new(
                "scope_budget",
                "task scope run budget exhausted",
            ));
        }
        s.total_runs += 1;
        let report =
            agent.id() != self.root && s.nodes.get(agent.id()).is_some_and(|n| n.factory.is_some());
        s.runs.insert(
            run.id().into(),
            TrackedRun {
                agent: agent.id().into(),
                handle: run.downgrade(),
                bound: false,
                notice_pending: report,
                outcome: None,
            },
        );
        s.revision += 1;
        Ok(())
    }
    pub(super) fn cancel_reservation(&self, id: &str) {
        let mut s = self.state.lock().unwrap();
        if s.runs.remove(id).is_some() {
            s.total_runs -= 1;
        }
        drop(s);
        self.notify();
    }
    pub(super) async fn record_run_reserved(&self, agent: &str, run: &RunHandle) {
        self.record(
            "opened",
            ControlEvent::ScopeOpened {
                root_agent: self.root.clone(),
            },
        )
        .await;
        self.record(
            &format!("run:{}:reserved", run.id()),
            ControlEvent::RunReserved {
                agent_id: agent.into(),
                run_id: run.id().into(),
            },
        )
        .await;
    }
    pub(super) async fn bind_run(&self, agent: &str, run: &RunHandle) {
        self.record(
            &format!("run:{}:bound", run.id()),
            ControlEvent::RunBound {
                agent_id: agent.into(),
                run_id: run.id().into(),
            },
        )
        .await;
        if let Some(r) = self.state.lock().unwrap().runs.get_mut(run.id()) {
            r.bound = true;
        }
        self.notify();
    }
    pub(super) async fn abandon_run(&self, agent: &str, run: &RunHandle) {
        self.record(
            &format!("run:{}:abandoned", run.id()),
            ControlEvent::RunAbandoned {
                agent_id: agent.into(),
                run_id: run.id().into(),
                reason: "initial_input_not_accepted".into(),
            },
        )
        .await;
        if let Some(r) = self.state.lock().unwrap().runs.get_mut(run.id()) {
            r.bound = true;
            r.notice_pending = false;
        }
        self.notify();
    }
    pub(super) fn attach_internal(&self, agent: AgentHandle, parent: &WorkContext) -> Result<()> {
        self.validate_caller(parent)?;
        if !agent.domain_identity().same_domain(&parent.control.domain) {
            return Err(RuntimeError::new(
                "tool_inheritance",
                "child must borrow parent tool objects",
            ));
        }
        let mut s = self.state.lock().unwrap();
        parent.admit_gate()?;
        if let Some(node) = s.nodes.get(agent.id()) {
            if node.parent.as_deref() != Some(parent.agent_id.as_str())
                || node.lifecycle != AgentLifecycle::Open
            {
                return Err(RuntimeError::new(
                    "parent_mismatch",
                    "an existing actor cannot be reparented or reopened",
                ));
            }
            return Ok(());
        }
        self.check_child_capacity(&s, &parent.agent_id)?;
        s.nodes.insert(
            agent.id().into(),
            Node {
                parent: Some(parent.agent_id.clone()),
                title: "Internal agent".into(),
                task: None,
                lifecycle: AgentLifecycle::Open,
                handle: Some(agent.downgrade()),
                journal: Some(agent.journal()),
                factory: None,
                serial: Arc::new(AsyncMutex::new(())),
                close_started: false,
            },
        );
        Ok(())
    }
    fn check_child_capacity(&self, state: &State, parent: &str) -> Result<()> {
        if state.phase != Phase::Open
            || state
                .nodes
                .get(parent)
                .is_none_or(|n| n.lifecycle != AgentLifecycle::Open)
        {
            return Err(RuntimeError::cancelled());
        }
        let live = state
            .nodes
            .values()
            .filter(|n| n.lifecycle != AgentLifecycle::Closed)
            .count()
            .saturating_sub(1);
        let mut depth = 0;
        let mut cursor = Some(parent);
        while let Some(id) = cursor {
            depth += 1;
            cursor = state.nodes.get(id).and_then(|n| n.parent.as_deref());
        }
        if live >= self.limits.max_agents || depth > self.limits.max_depth {
            return Err(RuntimeError::new(
                "backpressure",
                "agent capacity or depth limit reached",
            ));
        }
        Ok(())
    }
    fn descendant(s: &State, ancestor: &str, descendant: &str) -> bool {
        let mut cursor = s.nodes.get(descendant).and_then(|n| n.parent.as_deref());
        while let Some(id) = cursor {
            if id == ancestor {
                return true;
            }
            cursor = s.nodes.get(id).and_then(|n| n.parent.as_deref());
        }
        false
    }
    fn summary(s: &State, id: &str, caller: &str) -> Option<AgentSummary> {
        let node = s.nodes.get(id)?;
        let current = node
            .handle
            .as_ref()
            .and_then(WeakAgentHandle::upgrade)
            .and_then(|a| a.current_run());
        let controlled = Self::descendant(s, caller, id);
        Some(AgentSummary {
            id: id.into(),
            parent_id: node.parent.clone(),
            title: node.title.clone(),
            task: node.task.clone(),
            lifecycle: node.lifecycle,
            activity: types::activity(
                current.as_ref().map(RunHandle::snapshot).map(|s| s.state),
                node.lifecycle,
            ),
            current_run_id: current.as_ref().map(|r| r.id().into()),
            can_send: s.phase == Phase::Open
                && node.lifecycle == AgentLifecycle::Open
                && id != caller
                && node
                    .handle
                    .as_ref()
                    .and_then(WeakAgentHandle::upgrade)
                    .is_some_and(|h| !h.is_closing()),
            can_wait: s.phase == Phase::Open && controlled,
            can_close: s.phase == Phase::Open
                && controlled
                && node.lifecycle != AgentLifecycle::Closed,
        })
    }
}

pub(crate) struct IntakeGuard(Arc<TaskScope>);
impl Drop for IntakeGuard {
    fn drop(&mut self) {
        {
            let mut s = self.0.state.lock().unwrap();
            s.intake -= 1;
            s.revision += 1;
        }
        self.0.notify();
    }
}
