use super::controller::run_controller;
use super::{control::*, journal::*, ports::*, *};
use futures_util::FutureExt;
use rig_core::message::Message;
use std::{
    collections::{HashMap, VecDeque},
    panic::AssertUnwindSafe,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::Instant,
};

pub struct RootBindings {
    pub model: Arc<dyn ModelPort>,
    pub input: Arc<dyn InputPort>,
    pub tools: Box<dyn ToolScope>,
    pub journal: Arc<dyn AgentJournal>,
    pub initial_context: Vec<RecordedMessage>,
    pub policy: Arc<dyn AgentPolicy>,
    pub cooperation: super::cooperation::CooperationBindings,
}

#[derive(Clone, Default)]
pub struct AgentRuntime {
    closing: Arc<AtomicBool>,
    agents: Arc<Mutex<HashMap<String, Arc<AgentInner>>>>,
}

pub(super) struct AgentInner {
    id: String,
    runtime: RuntimeRef,
    membership: Mutex<Option<Arc<super::cooperation::TaskScope>>>,
    cooperation: super::cooperation::CooperationBindings,
    closing: AtomicBool,
    ready: AtomicBool,
    activity: watch::Sender<()>,
    current: Mutex<Option<RunHandle>>,
    runs: Mutex<HashMap<RunId, RunHandle>>,
    submission: Arc<tokio::sync::Mutex<()>>,
    journal: Arc<dyn AgentJournal>,
    input: Arc<dyn InputPort>,
    domain: ToolDomainIdentity,
    scope_shutdown: tokio_util::sync::CancellationToken,
    tx: mpsc::Sender<Command>,
    join: tokio::sync::Mutex<Option<JoinHandle<()>>>,
    shutdown: watch::Sender<Option<ShutdownReport>>,
}

#[derive(Clone)]
pub struct RuntimeRef {
    closing: std::sync::Weak<AtomicBool>,
    agents: std::sync::Weak<Mutex<HashMap<String, Arc<AgentInner>>>>,
}
impl RuntimeRef {
    pub fn upgrade(&self) -> Result<AgentRuntime> {
        Ok(AgentRuntime {
            closing: self
                .closing
                .upgrade()
                .ok_or_else(|| RuntimeError::new("runtime_closed", "runtime owner is gone"))?,
            agents: self
                .agents
                .upgrade()
                .ok_or_else(|| RuntimeError::new("runtime_closed", "runtime owner is gone"))?,
        })
    }
}
#[derive(Clone)]
pub(super) struct WeakAgentHandle(std::sync::Weak<AgentInner>);
impl WeakAgentHandle {
    pub(super) fn upgrade(&self) -> Option<AgentHandle> {
        self.0.upgrade().map(|inner| AgentHandle { inner })
    }
}

enum Command {
    Run(RunHandle, RunLimits),
    Replace(Vec<RecordedMessage>, oneshot::Sender<Result<()>>),
    Shutdown,
}

#[derive(Clone)]
pub struct AgentHandle {
    inner: Arc<AgentInner>,
}

impl AgentRuntime {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn reference(&self) -> RuntimeRef {
        RuntimeRef {
            closing: Arc::downgrade(&self.closing),
            agents: Arc::downgrade(&self.agents),
        }
    }
    pub async fn open_root(&self, id: String, bindings: RootBindings) -> Result<AgentHandle> {
        let (tx, rx) = mpsc::channel(MAX_UNFINISHED_RUNS);
        let inner = Arc::new(AgentInner {
            id: id.clone(),
            runtime: self.reference(),
            membership: Mutex::new(None),
            cooperation: bindings.cooperation.clone(),
            closing: AtomicBool::new(false),
            ready: AtomicBool::new(false),
            activity: watch::channel(()).0,
            current: Mutex::new(None),
            runs: Mutex::new(HashMap::new()),
            submission: Arc::new(tokio::sync::Mutex::new(())),
            journal: bindings.journal.clone(),
            input: bindings.input.clone(),
            domain: bindings.tools.domain_identity(),
            scope_shutdown: bindings.tools.shutdown_signal(),
            tx,
            join: tokio::sync::Mutex::new(None),
            shutdown: watch::channel(None).0,
        });
        {
            let mut agents = self.agents.lock().unwrap();
            if self.closing.load(Ordering::Acquire) {
                return Err(RuntimeError::new(
                    "runtime_closing",
                    "runtime admission is closed",
                ));
            }
            if agents.contains_key(&id) {
                return Err(RuntimeError::new(
                    "ownership",
                    "agent is already opening, open or draining",
                ));
            }
            agents.insert(id.clone(), inner.clone());
        }
        let agents = self.agents.clone();
        let owned = inner.clone();
        let (reply, receive) = oneshot::channel();
        *inner.join.lock().await = Some(tokio::spawn(async move {
            let opened = AssertUnwindSafe(bindings.journal.open(&id))
                .catch_unwind()
                .await
                .unwrap_or_else(|_| Err(RuntimeError::new("journal", "journal open panicked")));
            match opened {
                Ok(mut restored) => {
                    if restored.sequence == 0 {
                        let receipt = commit_confirmed(
                            bindings.journal.as_ref(),
                            &format!("bootstrap:{id}"),
                            vec![Fact::MessagesApplied {
                                run_id: String::new(),
                                version: restored.version + 1,
                                messages: bindings.initial_context.clone(),
                                reset: false,
                            }],
                        )
                        .await;
                        apply_restored(&mut restored, &receipt.facts, receipt.sequence);
                    }
                    owned.ready.store(true, Ordering::Release);
                    let _ = reply.send(Ok(AgentHandle {
                        inner: owned.clone(),
                    }));
                    controller(owned.clone(), bindings, restored, rx).await;
                    if let Some(scope) = (AgentHandle {
                        inner: owned.clone(),
                    })
                    .task_scope()
                    {
                        scope.actor_exited(&id);
                    }
                }
                Err(error) => {
                    owned.closing.store(true, Ordering::Release);
                    let _ = reply.send(Err(error));
                    close_bindings(&owned, &bindings, false).await;
                }
            }
            agents.lock().unwrap().remove(&id);
            owned.activity.send_replace(());
        }));
        receive
            .await
            .map_err(|_| RuntimeError::new("runtime", "agent opening supervisor failed"))?
    }
    pub async fn shutdown_until(&self, deadline: Instant) -> ShutdownReport {
        self.closing.store(true, Ordering::Release);
        let agents = self
            .agents
            .lock()
            .unwrap()
            .values()
            .cloned()
            .map(|inner| AgentHandle { inner })
            .collect::<Vec<_>>();
        let reports = futures_util::future::join_all(agents.into_iter().map(|agent| async move {
            let id = agent.id().to_string();
            (id, agent.shutdown_until(deadline).await)
        }))
        .await;
        let mut result = ShutdownReport {
            complete: true,
            ..Default::default()
        };
        for (id, report) in reports {
            if !report.complete {
                result.complete = false;
                result.pending_agents.push(id);
            }
            result.pending_runs.extend(report.pending_runs);
            result.errors.extend(report.errors);
        }
        result
    }

    pub fn get(&self, id: &str) -> Option<AgentHandle> {
        self.agents
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .map(|inner| AgentHandle { inner })
    }
}

impl AgentHandle {
    pub(super) fn downgrade(&self) -> WeakAgentHandle {
        WeakAgentHandle(Arc::downgrade(&self.inner))
    }
    pub(super) fn journal(&self) -> Arc<dyn AgentJournal> {
        self.inner.journal.clone()
    }
    pub(super) fn set_membership(&self, scope: Arc<super::cooperation::TaskScope>) {
        *self.inner.membership.lock().unwrap() = Some(scope);
    }
    pub fn task_scope(&self) -> Option<Arc<super::cooperation::TaskScope>> {
        self.inner.membership.lock().unwrap().clone().or_else(|| {
            self.current_run()
                .and_then(|r| r.control.scope.get().cloned())
        })
    }
    pub fn is_closed(&self) -> bool {
        self.inner
            .shutdown
            .borrow()
            .as_ref()
            .is_some_and(|s| s.complete)
    }
    pub fn domain_identity(&self) -> ToolDomainIdentity {
        self.inner.domain.clone()
    }
    pub fn id(&self) -> &str {
        &self.inner.id
    }
    pub async fn input_receipt(&self, command_key: &str) -> Result<Option<InputReceipt>> {
        Ok(self
            .inner
            .journal
            .resolve(&format!("input:{command_key}"))
            .await?
            .and_then(|receipt| {
                receipt.facts.into_iter().find_map(|f| {
                    if let Fact::InputAccepted { receipt, .. } = f {
                        Some(receipt)
                    } else {
                        None
                    }
                })
            }))
    }
    pub fn current_run(&self) -> Option<RunHandle> {
        self.inner.current.lock().unwrap().clone()
    }
    /// Lossy invalidations for observers. Read current_run/lifecycle after a
    /// change; observing never starts work or retains an Agent instance.
    pub fn subscribe_activity(&self) -> watch::Receiver<()> {
        self.inner.activity.subscribe()
    }
    pub fn run(&self, id: &str) -> Option<RunHandle> {
        self.inner.runs.lock().unwrap().get(id).cloned()
    }
    pub fn is_closing(&self) -> bool {
        self.inner.closing.load(Ordering::Acquire)
    }

    pub async fn start(
        &self,
        input: InputSubmission,
        limits: RunLimits,
    ) -> Result<(RunHandle, InputReceipt)> {
        self.start_with_id(new_id(), input, limits).await
    }
    pub async fn start_with_id(
        &self,
        run_id: String,
        input: InputSubmission,
        limits: RunLimits,
    ) -> Result<(RunHandle, InputReceipt)> {
        self.start_owned(run_id, input, limits, None, false).await
    }
    /// Queue a distinct logical task. This never changes the active Run's inbox.
    pub async fn enqueue(
        &self,
        input: InputSubmission,
        limits: RunLimits,
    ) -> Result<(RunHandle, InputReceipt)> {
        self.start_owned(new_id(), input, limits, None, true).await
    }
    /// Internal, Work-owned helper. Interactive collaboration uses TaskScope::spawn.
    pub async fn start_helper(
        &self,
        mut input: InputSubmission,
        limits: RunLimits,
        parent: WorkContext,
    ) -> Result<(RunHandle, InputReceipt)> {
        if input.origin.is_user() {
            input.origin = InputOrigin::Delegation {
                parent_agent: parent.agent_id.clone(),
                scope_id: parent.agents()?.id().into(),
            };
            input.effect = InputEffect::Cooperate;
        }
        self.start_owned(new_id(), input, limits, Some(parent), false)
            .await
    }
    async fn start_owned(
        &self,
        run_id: String,
        input: InputSubmission,
        limits: RunLimits,
        parent: Option<WorkContext>,
        enqueue: bool,
    ) -> Result<(RunHandle, InputReceipt)> {
        if limits.max_steps == 0 || limits.max_parallel_tools == 0 {
            return Err(RuntimeError::new("limits", "run limits must be positive"));
        }
        let serial = self.inner.submission.clone().lock_owned().await;
        if self.is_closing() {
            return Err(RuntimeError::new(
                "agent_closing",
                "agent admission is closed",
            ));
        }
        if !self.inner.ready.load(Ordering::Acquire) {
            return Err(RuntimeError::new("agent_opening", "agent is still opening"));
        }
        let submission_fingerprint = input.fingerprint();
        if let Some(receipt) = self
            .inner
            .journal
            .resolve(&format!("input:{}", input.command_key))
            .await?
        {
            let input = receipt
                .facts
                .into_iter()
                .find_map(|f| {
                    if let Fact::InputAccepted { receipt, .. } = f {
                        Some(receipt)
                    } else {
                        None
                    }
                })
                .ok_or_else(|| {
                    RuntimeError::new("command_conflict", "invalid input command receipt")
                })?;
            if input.fingerprint != submission_fingerprint {
                return Err(RuntimeError::new(
                    "command_conflict",
                    "command key was reused for different input",
                ));
            }
            let run = self.run(&input.run_id).ok_or_else(|| {
                RuntimeError::new(
                    "run_recovered",
                    "command was accepted by an earlier runtime; query its durable receipt",
                )
            })?;
            return Ok((run, input));
        }
        if !enqueue
            && self
                .inner
                .runs
                .lock()
                .unwrap()
                .values()
                .any(|r| !matches!(r.snapshot().state, RunState::Finished { .. }))
        {
            return Err(RuntimeError::new(
                "agent_busy",
                "target the active run to steer it",
            ));
        }
        if enqueue
            && self
                .inner
                .runs
                .lock()
                .unwrap()
                .values()
                .filter(|run| !matches!(run.snapshot().state, RunState::Finished { .. }))
                .count()
                >= MAX_UNFINISHED_RUNS
        {
            return Err(RuntimeError::new(
                "run_capacity",
                "unfinished run capacity reached",
            ));
        }
        if self.run(&run_id).is_some() || self.inner.journal.run_exists(&run_id).await? {
            return Err(RuntimeError::new(
                "run_conflict",
                "run id has already been used",
            ));
        }
        let run = RunHandle {
            control: RunControl::new(
                run_id.clone(),
                self.inner.journal.clone(),
                self.inner.input.clone(),
                parent.clone(),
                self.inner.domain.clone(),
                self.inner.scope_shutdown.clone(),
            ),
        };
        let _ = run.control.activity.set(self.inner.activity.clone());
        let scope = if let Some(scope) = self.inner.membership.lock().unwrap().clone() {
            scope
        } else if let Some(parent) = &parent {
            parent.agents()?
        } else {
            super::cooperation::TaskScope::new(
                self.clone(),
                &run,
                self.inner.runtime.clone(),
                self.inner.cooperation.clone(),
            )
        };
        if let Some(parent) = &parent {
            scope.attach_internal(self.clone(), parent)?;
            self.set_membership(scope.clone());
        }
        run.control.scope.set(scope.clone()).ok();
        if let Some(parent) = &parent {
            if !parent.control.domain.same_domain(&self.inner.domain) {
                return Err(RuntimeError::new(
                    "tool_inheritance",
                    "a child must borrow the parent tool domain",
                ));
            }
            parent.admit()?;
            scope.reserve_run(self.clone(), &run)?;
            let mut gate = parent.control.gate.lock().unwrap();
            if gate.intent.is_some()
                || gate.steering_intake > 0
                || gate
                    .inbox
                    .values()
                    .any(|i| i.receipt.effect == InputEffect::Steer)
                || parent.cancellation.is_cancelled()
            {
                drop(gate);
                scope.cancel_reservation(run.id());
                return Err(RuntimeError::cancelled());
            }
            gate.children.insert(run_id.clone(), run.clone());
        } else {
            scope.reserve_run(self.clone(), &run)?;
        }
        // Queue the owned admission task before awaiting it; abandoning a caller
        // cannot strand a half-started Run outside supervision.
        if !self
            .current_run()
            .is_some_and(|r| !matches!(r.snapshot().state, RunState::Finished { .. }))
        {
            *self.inner.current.lock().unwrap() = Some(run.clone());
            self.inner.activity.send_replace(());
        }
        self.inner
            .runs
            .lock()
            .unwrap()
            .insert(run_id.clone(), run.clone());
        let (reply, receive) = oneshot::channel();
        let inner = self.inner.clone();
        let accepted_run = run.clone();
        let job = tokio::spawn(async move {
            let _serial = serial;
            scope.record_run_reserved(&inner.id, &accepted_run).await;
            if let Some(parent) = parent {
                commit_confirmed(
                    parent.control.journal.as_ref(),
                    &format!("child:{run_id}"),
                    vec![Fact::ChildBound {
                        run_id: parent.run_id.clone(),
                        child_agent: inner.id.clone(),
                        child_run: run_id.clone(),
                        step: parent.step,
                    }],
                )
                .await;
            }
            let result = accepted_run.accept_initial(input).await;
            if result.is_ok() {
                scope.bind_run(&inner.id, &accepted_run).await;
            } else {
                commit_confirmed(
                    inner.journal.as_ref(),
                    &format!("run:{run_id}:rejected"),
                    vec![Fact::RunQueued {
                        run_id: run_id.clone(),
                    }],
                )
                .await;
                scope.abandon_run(&inner.id, &accepted_run).await;
            }
            if inner.closing.load(Ordering::Acquire) {
                accepted_run.request_stop(StopReason::Shutdown);
            }
            if result.is_err() {
                accepted_run
                    .control
                    .choose(EndIntent::Failed("initial input was not accepted".into()));
            }
            let _ = inner
                .tx
                .send(Command::Run(accepted_run.clone(), limits))
                .await;
            let _ = reply.send(result);
        });
        // The admission job itself isn't part of the inbox fence (it joins before
        // the controller starts); retain its handle with the Run.
        {
            let mut jobs = run.control.intake_jobs.lock().unwrap();
            jobs.retain(|job| !job.is_finished());
            jobs.push(job);
        }
        let receipt = receive
            .await
            .map_err(|_| RuntimeError::new("runtime", "run admission failed"))??;
        Ok((run, receipt))
    }

    pub async fn replace_context(&self, messages: Vec<RecordedMessage>) -> Result<()> {
        let _serial = self.inner.submission.lock().await;
        if self.is_closing() {
            return Err(RuntimeError::new("agent_closing", "agent is closing"));
        }
        if let Some(run) = self.current_run() {
            if !matches!(run.snapshot().state, RunState::Finished { .. }) {
                return Err(RuntimeError::new(
                    "agent_busy",
                    "context replacement requires a settled run",
                ));
            }
        }
        let (reply, receive) = oneshot::channel();
        self.inner
            .tx
            .send(Command::Replace(messages, reply))
            .await
            .map_err(|_| RuntimeError::new("runtime", "controller is closed"))?;
        receive
            .await
            .map_err(|_| RuntimeError::new("runtime", "context replacement observer closed"))?
    }

    pub async fn shutdown_until(&self, deadline: Instant) -> ShutdownReport {
        if !self.inner.closing.swap(true, Ordering::AcqRel) {
            self.inner.activity.send_replace(());
            for run in self.inner.runs.lock().unwrap().values() {
                run.request_stop(StopReason::Shutdown);
            }
            self.inner.scope_shutdown.cancel();
            let inner = self.inner.clone();
            // Join an in-progress start before enqueueing Shutdown. Control is
            // closed immediately above, without waiting for the submission lock.
            tokio::spawn(async move {
                let _submission = inner.submission.lock().await;
                if let Some(run) = inner.current.lock().unwrap().as_ref() {
                    run.request_stop(StopReason::Shutdown);
                }
                let _ = inner.tx.send(Command::Shutdown).await;
            });
        }
        let mut shutdown = self.inner.shutdown.subscribe();
        let waiting = async {
            loop {
                if let Some(report) = shutdown.borrow().as_ref().filter(|r| r.complete) {
                    return report.clone();
                }
                if shutdown.changed().await.is_err() {
                    break;
                }
            }
            ShutdownReport {
                errors: vec!["shutdown supervisor unavailable".into()],
                ..Default::default()
            }
        };
        match tokio::time::timeout_at(deadline, waiting).await {
            Ok(report) if report.complete => {
                match tokio::time::timeout_at(deadline, self.inner.join.lock()).await {
                    Ok(mut owned) => {
                        if let Some(join) = owned.as_mut() {
                            match tokio::time::timeout_at(deadline, join).await {
                                Ok(Ok(())) => {
                                    *owned = None;
                                }
                                Ok(Err(error)) => {
                                    return ShutdownReport {
                                        errors: vec![format!("supervisor failed: {error}")],
                                        ..Default::default()
                                    };
                                }
                                Err(_) => {
                                    return ShutdownReport {
                                        errors: vec!["supervisor is still finalizing".into()],
                                        ..Default::default()
                                    };
                                }
                            }
                        }
                        report
                    }
                    Err(_) => ShutdownReport {
                        errors: vec!["supervisor join is pending".into()],
                        ..Default::default()
                    },
                }
            }
            Ok(report) => report,
            Err(_) => ShutdownReport {
                complete: false,
                pending_agents: vec![self.inner.id.clone()],
                pending_runs: self
                    .inner
                    .runs
                    .lock()
                    .unwrap()
                    .values()
                    .filter(|r| !matches!(r.snapshot().state, RunState::Finished { .. }))
                    .map(|r| r.snapshot())
                    .collect(),
                errors: self
                    .inner
                    .shutdown
                    .borrow()
                    .as_ref()
                    .map(|r| r.errors.clone())
                    .unwrap_or_default(),
            },
        }
    }
}

async fn controller(
    inner: Arc<AgentInner>,
    bindings: RootBindings,
    restored: RestoredAgent,
    mut rx: mpsc::Receiver<Command>,
) {
    let mut messages = if restored.sequence == 0 {
        bindings.initial_context.clone()
    } else {
        restored.messages
    };
    if !matches!(
        messages.first(),
        Some(RecordedMessage {
            message: Message::System { .. },
            ..
        })
    ) {
        if let Some(
            system @ RecordedMessage {
                message: Message::System { .. },
                ..
            },
        ) = bindings.initial_context.first()
        {
            messages.insert(0, system.clone());
        }
    }
    let mut version = restored.version;
    let mut finished = VecDeque::new();
    while let Some(command) = rx.recv().await {
        match command {
            Command::Run(run, limits) => {
                *inner.current.lock().unwrap() = Some(run.clone());
                run.control.gate.lock().unwrap().started = true;
                run.control.publish();
                run_controller(
                    &inner.id,
                    &bindings,
                    &run,
                    limits,
                    &mut messages,
                    &mut version,
                )
                .await;
                finished.push_back(run.id().to_owned());
                if finished.len() > RETAINED_FINISHED_RUNS {
                    if let Some(oldest) = finished.pop_front() {
                        inner.runs.lock().unwrap().remove(&oldest);
                    }
                }
            }
            Command::Replace(replacement, reply) => {
                version += 1;
                commit_confirmed(
                    bindings.journal.as_ref(),
                    &new_id(),
                    vec![Fact::MessagesApplied {
                        run_id: String::new(),
                        version,
                        messages: replacement.clone(),
                        reset: true,
                    }],
                )
                .await;
                messages = replacement;
                let _ = reply.send(Ok(()));
            }
            Command::Shutdown => break,
        }
    }
    close_bindings(&inner, &bindings, true).await;
}

async fn close_bindings(inner: &AgentInner, bindings: &RootBindings, journal_owned: bool) {
    // A deadline bounds each waiting call, not ownership. Keep the index, journal
    // lease and supervisor alive until every root resource actually closes.
    loop {
        let report = AssertUnwindSafe(
            bindings
                .tools
                .shutdown(Instant::now() + std::time::Duration::from_secs(5)),
        )
        .catch_unwind()
        .await
        .unwrap_or_else(|_| ShutdownReport {
            errors: vec!["resource shutdown panicked; ownership retained".into()],
            ..Default::default()
        });
        inner.shutdown.send_replace(Some(ShutdownReport {
            complete: false,
            pending_agents: vec![inner.id.clone()],
            ..report.clone()
        }));
        if report.complete {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    if journal_owned {
        loop {
            if bindings.journal.close().await.is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }
    inner.shutdown.send_replace(Some(ShutdownReport {
        complete: true,
        ..Default::default()
    }));
}
