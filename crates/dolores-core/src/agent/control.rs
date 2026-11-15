use super::{journal::*, *};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;

pub(crate) struct AcceptedInput {
    pub receipt: InputReceipt,
    pub message: rig_core::message::Message,
}

pub(crate) struct Gate {
    pub intent: Option<EndIntent>,
    pub intake: usize,
    pub steering_intake: usize,
    pub inbox: BTreeMap<u64, AcceptedInput>,
    pub watermark: u64,
    pub adopting_watermark: u64,
    pub adopting_inputs: usize,
    pub waiting_inputs: usize,
    pub waiting_messages: usize,
    pub step_cancel: CancellationToken,
    pub active_work: usize,
    pub finished: bool,
    pub started: bool,
    pub stage: Stage,
    pub children: BTreeMap<RunId, RunHandle>,
}

pub(crate) struct RunControl {
    pub id: RunId,
    pub scope: std::sync::OnceLock<Arc<super::cooperation::TaskScope>>,
    pub gate: Mutex<Gate>,
    pub changed: Notify,
    pub state: watch::Sender<RunSnapshot>,
    pub activity: std::sync::OnceLock<watch::Sender<()>>,
    pub journal: Arc<dyn AgentJournal>,
    pub input: Arc<dyn super::ports::InputPort>,
    pub parent: Option<WorkContext>,
    pub domain: ToolDomainIdentity,
    pub stop: CancellationToken,
    /// Intake jobs are owned here until joined, even when their HTTP waiter disappears.
    pub intake_jobs: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    pub intake_serial: tokio::sync::Mutex<()>,
}

impl RunControl {
    pub fn new(
        id: RunId,
        journal: Arc<dyn AgentJournal>,
        input: Arc<dyn super::ports::InputPort>,
        parent: Option<WorkContext>,
        domain: ToolDomainIdentity,
        lifetime: CancellationToken,
    ) -> Arc<Self> {
        let snapshot = RunSnapshot {
            run_id: id.clone(),
            state: RunState::Queued,
            pending_inputs: 0,
            input_watermark: 0,
            active_work: 0,
        };
        Arc::new(Self {
            id,
            scope: std::sync::OnceLock::new(),
            journal,
            input,
            parent,
            domain,
            stop: lifetime.child_token(),
            gate: Mutex::new(Gate {
                intent: None,
                intake: 0,
                steering_intake: 0,
                inbox: BTreeMap::new(),
                watermark: 0,
                adopting_watermark: 0,
                adopting_inputs: 0,
                waiting_inputs: 0,
                waiting_messages: 0,
                step_cancel: CancellationToken::new(),
                active_work: 0,
                finished: false,
                started: false,
                stage: Stage::Preparing,
                children: BTreeMap::new(),
            }),
            changed: Notify::new(),
            state: watch::channel(snapshot).0,
            activity: std::sync::OnceLock::new(),
            intake_jobs: Mutex::new(vec![]),
            intake_serial: tokio::sync::Mutex::new(()),
        })
    }
    pub fn publish(&self) {
        let gate = self.gate.lock().unwrap();
        if gate.finished {
            return;
        }
        self.state.send_modify(|snapshot| {
            snapshot.state = match &gate.intent {
                Some(intent) => RunState::Draining {
                    intent: intent.clone(),
                },
                None if !gate.started => RunState::Queued,
                None => RunState::Active {
                    stage: if gate.waiting_inputs > 0 {
                        Stage::AwaitingInput
                    } else if gate.waiting_messages > 0 {
                        Stage::AwaitingMessages
                    } else {
                        gate.stage.clone()
                    },
                },
            };
            snapshot.pending_inputs = gate.intake + gate.inbox.len() + gate.adopting_inputs;
            snapshot.input_watermark = gate.watermark;
            snapshot.active_work = gate.active_work;
        });
        self.notify_activity();
    }
    pub(crate) fn notify_activity(&self) {
        if let Some(activity) = self.activity.get() {
            activity.send_replace(());
        }
    }
    pub fn choose(&self, intent: EndIntent) -> bool {
        let chosen = {
            let mut gate = self.gate.lock().unwrap();
            if gate.intent.is_some() {
                return false;
            }
            if matches!(intent, EndIntent::Completed)
                && (gate.intake > 0
                    || !gate.inbox.is_empty()
                    || gate.adopting_inputs > 0
                    || gate
                        .children
                        .values()
                        .any(|r| !matches!(r.snapshot().state, RunState::Finished { .. })))
            {
                return false;
            }
            gate.intent = Some(intent);
            self.stop.cancel();
            gate.step_cancel.cancel();
            true
        };
        let children = self
            .gate
            .lock()
            .unwrap()
            .children
            .values()
            .cloned()
            .collect::<Vec<_>>();
        for child in children {
            child.request_stop(StopReason::Parent);
        }
        if let Some(scope) = self.scope.get() {
            scope.on_intent(&self.id);
        }
        self.publish();
        self.changed.notify_waiters();
        chosen
    }
    pub async fn wait_intake(&self) {
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.gate.lock().unwrap().intake == 0 {
                return;
            }
            notified.await;
        }
    }
}

/// Commit uncertainty retains the supervisor's responsibility. A failed waiter does
/// not turn an unacknowledged commit into permission to repeat external work.
pub(crate) async fn commit_confirmed(
    journal: &dyn AgentJournal,
    key: &str,
    facts: Vec<Fact>,
) -> CommitReceipt {
    loop {
        use futures_util::FutureExt;
        if let Ok(Ok(receipt)) = std::panic::AssertUnwindSafe(journal.commit(key, facts.clone()))
            .catch_unwind()
            .await
        {
            return receipt;
        }
        if let Ok(Ok(Some(receipt))) = std::panic::AssertUnwindSafe(journal.resolve(key))
            .catch_unwind()
            .await
        {
            return receipt;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

#[derive(Clone)]
pub struct RunHandle {
    pub(crate) control: Arc<RunControl>,
}
#[derive(Clone)]
pub(super) struct WeakRunHandle(std::sync::Weak<RunControl>);
impl WeakRunHandle {
    pub(super) fn upgrade(&self) -> Option<RunHandle> {
        self.0.upgrade().map(|control| RunHandle { control })
    }
}
impl RunHandle {
    pub(super) fn downgrade(&self) -> WeakRunHandle {
        WeakRunHandle(Arc::downgrade(&self.control))
    }
    pub fn has_pending_input(&self) -> bool {
        let gate = self.control.gate.lock().unwrap();
        gate.intake > 0 || !gate.inbox.is_empty()
    }
    pub fn id(&self) -> &str {
        &self.control.id
    }
    pub fn snapshot(&self) -> RunSnapshot {
        self.control.state.borrow().clone()
    }
    pub fn subscribe(&self) -> RunSubscription {
        RunSubscription {
            receiver: self.control.state.subscribe(),
        }
    }
    pub fn request_stop(&self, reason: StopReason) -> StopReceipt {
        {
            let gate = self.control.gate.lock().unwrap();
            if gate.finished {
                return StopReceipt::AlreadyFinished;
            }
            if let Some(intent) = &gate.intent {
                return if matches!(intent, EndIntent::Interrupted(_)) {
                    StopReceipt::AlreadyStopping
                } else {
                    StopReceipt::AlreadyFinalizing
                };
            }
        }
        if self.control.choose(EndIntent::Interrupted(reason)) {
            StopReceipt::AcceptedLocal
        } else {
            self.request_stop(StopReason::User)
        }
    }
    pub async fn wait(&self) -> Result<RunOutcome> {
        let mut state = self.subscribe();
        loop {
            if let RunState::Finished { outcome } = state.snapshot().state {
                return Ok(outcome.clone());
            }
            state.changed().await?;
        }
    }
    pub async fn stop_until(&self, deadline: tokio::time::Instant) -> StopReport {
        self.request_stop(StopReason::User);
        match tokio::time::timeout_at(deadline, self.wait()).await {
            Ok(Ok(outcome)) => StopReport::Finished(outcome),
            _ => StopReport::Pending(self.snapshot()),
        }
    }
    pub async fn steer(&self, input: InputSubmission) -> Result<InputReceipt> {
        self.accept_input(input, false).await
    }
    pub(super) async fn accept_initial(&self, input: InputSubmission) -> Result<InputReceipt> {
        self.accept_input(input, true).await
    }
    async fn accept_input(&self, input: InputSubmission, initial: bool) -> Result<InputReceipt> {
        if input.command_key.is_empty() {
            return Err(RuntimeError::new("input", "command key cannot be empty"));
        }
        // Fast idempotent retry, even after the run has finished.
        let fingerprint = input.fingerprint();
        let key = format!("input:{}", input.command_key);
        if let Some(receipt) = self.control.journal.resolve(&key).await? {
            let receipt = receipt_input(receipt, self.id())?;
            if receipt.fingerprint != fingerprint {
                return Err(RuntimeError::new(
                    "command_conflict",
                    "command key was already used for different input",
                ));
            }
            return Ok(receipt);
        }
        if self.control.gate.lock().unwrap().intent.is_some() {
            return Err(RuntimeError::new(
                "run_closing",
                "the targeted run is closing; retain the draft",
            ));
        }
        let scope_ticket = if let Some(scope) = self.control.scope.get() {
            Some(scope.reserve_intake()?)
        } else {
            None
        };
        let steering = input.effect == InputEffect::Steer;
        let notice = input.origin.is_notice();
        {
            let mut gate = self.control.gate.lock().unwrap();
            if gate.intent.is_some() {
                return Err(RuntimeError::new(
                    "run_closing",
                    "the targeted run is closing; retain the draft",
                ));
            }
            if !notice
                && gate.intake + gate.inbox.len() + gate.adopting_inputs >= MAX_PENDING_INPUTS
            {
                return Err(RuntimeError::new(
                    "input_capacity",
                    "pending input capacity reached; retain the draft and retry later",
                ));
            }
            gate.intake += 1;
            if steering {
                gate.steering_intake += 1;
            } // Fence only superseding input.
        }
        self.control.publish();
        let (reply, receive) = tokio::sync::oneshot::channel();
        let control = self.control.clone();
        let job = tokio::spawn(async move {
            let _scope_ticket = scope_ticket;
            let _serial = control.intake_serial.lock().await;
            let prepared = std::panic::AssertUnwindSafe(control.input.prepare(
                input.content,
                &control.id,
                control.stop.clone(),
            ));
            use futures_util::FutureExt;
            let prepared = prepared
                .catch_unwind()
                .await
                .unwrap_or_else(|_| Err(RuntimeError::new("input", "input adapter panicked")));
            let content = match prepared {
                Ok(content) => content,
                Err(error) => {
                    {
                        let mut gate = control.gate.lock().unwrap();
                        gate.intake -= 1;
                        if steering {
                            gate.steering_intake -= 1;
                        }
                    }
                    control.publish();
                    control.changed.notify_waiters();
                    let _ = reply.send(Err(error));
                    return;
                }
            };
            let receipt = InputReceipt {
                input_id: input.command_key.clone(),
                run_id: control.id.clone(),
                command_key: input.command_key,
                fingerprint: fingerprint.clone(),
                sequence: 0,
                origin: input.origin,
                effect: input.effect,
            };
            let message = rig_core::message::Message::User { content };
            let committed = commit_confirmed(
                control.journal.as_ref(),
                &key,
                if initial {
                    vec![
                        Fact::RunQueued {
                            run_id: control.id.clone(),
                        },
                        Fact::InputAccepted {
                            receipt,
                            message,
                            source: input.source.clone(),
                        },
                    ]
                } else {
                    vec![Fact::InputAccepted {
                        receipt,
                        message,
                        source: input.source,
                    }]
                },
            )
            .await;
            let result = receipt_input(committed.clone(), &control.id).and_then(|receipt| {
                if receipt.fingerprint != fingerprint {
                    Err(RuntimeError::new(
                        "command_conflict",
                        "command key was reused for different input",
                    ))
                } else {
                    Ok(receipt)
                }
            });
            for fact in &committed.facts {
                if let Fact::InputAccepted {
                    receipt, message, ..
                } = fact
                {
                    if let Some(scope) = control.scope.get() {
                        let agent = scope.agent_for_run(&control.id);
                        if let Some(agent) = agent {
                            scope.note_input(&agent, receipt, message);
                        }
                    }
                }
            }
            let mut superseded = false;
            {
                let mut gate = control.gate.lock().unwrap();
                for fact in committed.facts {
                    if let Fact::InputAccepted {
                        receipt, message, ..
                    } = fact
                    {
                        // A duplicate command has exactly one adoption, including concurrent retries.
                        if result.is_ok()
                            && receipt.sequence > gate.watermark.max(gate.adopting_watermark)
                        {
                            use std::collections::btree_map::Entry;
                            if let Entry::Vacant(entry) = gate.inbox.entry(receipt.sequence) {
                                entry.insert(AcceptedInput { receipt, message });
                                superseded = steering;
                            }
                        }
                    }
                }
                if superseded {
                    gate.step_cancel.cancel();
                } // Only a new accepted input supersedes a step.
            }
            let children = control
                .gate
                .lock()
                .unwrap()
                .children
                .values()
                .cloned()
                .collect::<Vec<_>>();
            if superseded {
                for child in children {
                    child.request_stop(StopReason::Superseded);
                }
            }
            if superseded {
                if let Some(scope) = control.scope.get() {
                    scope.supersede_descendants(&control.id);
                }
            }
            {
                let mut gate = control.gate.lock().unwrap();
                gate.intake -= 1;
                if steering {
                    gate.steering_intake -= 1;
                }
            }
            control.publish();
            control.changed.notify_waiters();
            if let Some(scope) = control.scope.get() {
                scope.notify();
            }
            let _ = reply.send(result);
        });
        {
            let mut jobs = self.control.intake_jobs.lock().unwrap();
            jobs.retain(|job| !job.is_finished());
            jobs.push(job);
        }
        receive
            .await
            .map_err(|_| RuntimeError::new("runtime", "input intake supervisor failed"))?
    }
}
fn receipt_input(receipt: CommitReceipt, run: &str) -> Result<InputReceipt> {
    receipt
        .facts
        .into_iter()
        .find_map(|fact| match fact {
            Fact::InputAccepted { receipt, .. } if receipt.run_id == run => Some(receipt),
            _ => None,
        })
        .ok_or_else(|| {
            RuntimeError::new(
                "command_conflict",
                "command key belongs to another run or command",
            )
        })
}

/// A work context carries the same short admission gate as stop and steering.
/// Drivers call admit immediately before starting their external effect.
#[derive(Clone)]
pub struct WorkContext {
    pub agent_id: String,
    pub run_id: RunId,
    pub work_id: String,
    pub step: usize,
    pub input_watermark: u64,
    pub cancellation: CancellationToken,
    pub(crate) control: Arc<RunControl>,
}
impl WorkContext {
    pub fn agents(&self) -> Result<Arc<super::cooperation::TaskScope>> {
        let scope = self
            .control
            .scope
            .get()
            .cloned()
            .ok_or_else(|| RuntimeError::new("not_agent_context", "no task scope"))?;
        scope.validate_caller(self)?;
        Ok(scope)
    }
    pub fn waiting_for_input(&self) -> InputWait {
        self.control.gate.lock().unwrap().waiting_inputs += 1;
        self.control.publish();
        InputWait {
            control: self.control.clone(),
            messages: false,
        }
    }
    pub fn waiting_for_messages(&self) -> InputWait {
        self.control.gate.lock().unwrap().waiting_messages += 1;
        self.control.publish();
        InputWait {
            control: self.control.clone(),
            messages: true,
        }
    }

    fn intake_owner(&self) -> Option<Arc<RunControl>> {
        if self.control.gate.lock().unwrap().steering_intake > 0 {
            Some(self.control.clone())
        } else {
            self.control.parent.as_ref().and_then(Self::intake_owner)
        }
    }
    pub async fn wait_for_admission(&self) -> Result<()> {
        loop {
            match self.admit() {
                Ok(()) => return Ok(()),
                Err(error) if error.kind == "input_pending" => {}
                Err(error) => return Err(error),
            }
            let Some(owner) = self.intake_owner() else {
                continue;
            };
            let changed = owner.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self
                .intake_owner()
                .is_none_or(|current| !Arc::ptr_eq(&current, &owner))
            {
                continue;
            }
            tokio::select! { _ = changed => {}, _ = self.cancellation.cancelled() => return Err(RuntimeError::cancelled()) }
        }
    }

    pub fn admit(&self) -> Result<()> {
        if self
            .control
            .scope
            .get()
            .is_some_and(|s| !s.allows_work(&self.run_id))
        {
            return Err(RuntimeError::cancelled());
        }
        self.admit_gate()
    }
    /// Used while the scope registry is locked: the global lock order is
    /// scope -> run gate, never run gate -> scope.
    pub(crate) fn admit_gate(&self) -> Result<()> {
        let gate = self.control.gate.lock().unwrap();
        if gate.intent.is_some()
            || gate.watermark != self.input_watermark
            || gate
                .inbox
                .values()
                .any(|i| i.receipt.effect == InputEffect::Steer)
            || self.cancellation.is_cancelled()
        {
            return Err(RuntimeError::cancelled());
        }
        if gate.steering_intake > 0 {
            return Err(RuntimeError::new(
                "input_pending",
                "input intake has temporarily fenced admission",
            ));
        }
        drop(gate);
        if let Some(parent) = &self.control.parent {
            parent.admit_gate()?;
        }
        Ok(())
    }
}

/// Consumers receive owned snapshots and cannot hold a watch borrow across await
/// (which would otherwise block the controller's synchronous publication).
pub struct RunSubscription {
    receiver: watch::Receiver<RunSnapshot>,
}
impl RunSubscription {
    pub fn snapshot(&self) -> RunSnapshot {
        self.receiver.borrow().clone()
    }
    pub async fn changed(&mut self) -> Result<RunSnapshot> {
        self.receiver
            .changed()
            .await
            .map_err(|_| RuntimeError::new("runtime", "run observer closed before settlement"))?;
        Ok(self.snapshot())
    }
}

/// A progress guard; the enclosing supervised tool still owns the actual request.
pub struct InputWait {
    control: Arc<RunControl>,
    messages: bool,
}
impl Drop for InputWait {
    fn drop(&mut self) {
        {
            let mut gate = self.control.gate.lock().unwrap();
            if self.messages {
                gate.waiting_messages -= 1;
            } else {
                gate.waiting_inputs -= 1;
            }
        }
        self.control.publish();
    }
}
