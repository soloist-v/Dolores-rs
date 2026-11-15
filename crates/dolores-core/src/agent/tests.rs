use super::{journal::*, ports::*, *};
use async_trait::async_trait;
use rig_core::message::{Message, ToolCall, ToolFunction, ToolName, UserContent};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use tokio::{
    sync::Semaphore,
    time::{Duration, Instant, timeout},
};

struct Harness {
    requests: Mutex<Vec<ContextSnapshot>>,
    model_started: Semaphore,
    model_release: Semaphore,
    tool_started: Semaphore,
    tool_release: Semaphore,
    calls: AtomicUsize,
    work: Mutex<Vec<WorkContext>>,
    close_calls: AtomicUsize,
    domain: ToolDomainIdentity,
    block_model: bool,
    block_tool: bool,
    wait_for_model_cleanup: bool,
    return_tools: bool,
    multiple_tools: bool,
    started_tools: Mutex<Vec<String>>,
    malformed_tool_result: bool,
    unknown_new_context: bool,
    invalid_arguments: bool,
    model_unknown: bool,
}
impl Default for Harness {
    fn default() -> Self {
        Self {
            work: Mutex::new(vec![]),
            domain: ToolDomainIdentity::default(),
            requests: Mutex::new(vec![]),
            model_started: Semaphore::new(0),
            model_release: Semaphore::new(0),
            tool_started: Semaphore::new(0),
            tool_release: Semaphore::new(0),
            calls: AtomicUsize::new(0),
            close_calls: AtomicUsize::new(0),
            block_model: false,
            block_tool: false,
            wait_for_model_cleanup: false,
            return_tools: false,
            multiple_tools: false,
            started_tools: Mutex::new(vec![]),
            malformed_tool_result: false,
            unknown_new_context: false,
            invalid_arguments: false,
            model_unknown: false,
        }
    }
}
struct Prepared {
    harness: Arc<Harness>,
    context: ContextSnapshot,
}
struct Model(Arc<Harness>);
#[async_trait]
impl ModelPort for Model {
    async fn prepare(&self, context: ContextSnapshot) -> Result<PreparedStep> {
        let prepared = Arc::new(Prepared {
            harness: self.0.clone(),
            context,
        });
        Ok(PreparedStep {
            specification: serde_json::json!({"model":"test"}),
            model: prepared.clone(),
            tools: prepared,
            retries: if self.0.model_unknown { 3 } else { 0 },
            max_parallel_tools: 2,
        })
    }
}
#[async_trait]
impl ModelRequest for Prepared {
    async fn invoke(&self, work: WorkContext) -> Result<ModelObservation> {
        work.admit()?;
        self.harness
            .requests
            .lock()
            .unwrap()
            .push(self.context.clone());
        self.harness.model_started.add_permits(1);
        if self.harness.model_unknown {
            let mut error = RuntimeError::new("remote_unknown", "provider effect is unconfirmed");
            error.retryable = true;
            error.unknown_effects.push(work.work_id);
            return Err(error);
        }
        if self.context.step == 0 && self.harness.block_model {
            tokio::select! {
                _ = work.cancellation.cancelled() => {
                    if self.harness.wait_for_model_cleanup { self.harness.model_release.acquire().await.unwrap().forget(); }
                    return Err(RuntimeError::cancelled());
                },
                permit = self.harness.model_release.acquire() => permit.unwrap().forget(),
            }
        }
        let calls = if self.context.step == 0 && self.harness.return_tools {
            let names = if self.harness.multiple_tools {
                vec!["a", "b", "barrier", "c", "d"]
            } else {
                vec!["fixture"]
            };
            names
                .into_iter()
                .map(|name| {
                    ToolCall::from_wire(
                        format!("call_{name}"),
                        if self.harness.invalid_arguments {
                            ToolFunction::parse(ToolName::new(name).unwrap(), "[1]")
                        } else {
                            ToolFunction::new(ToolName::new(name).unwrap(), serde_json::json!({}))
                        },
                    )
                })
                .collect::<Vec<_>>()
        } else {
            vec![]
        };
        let mut message = if calls.is_empty() {
            Message::assistant("done")
        } else {
            Message::Assistant(rig_core::message::AssistantMessage::new(
                calls
                    .iter()
                    .cloned()
                    .map(rig_core::message::AssistantContent::ToolCall)
                    .collect::<Vec<_>>(),
            ))
        };
        if let Message::Assistant(message) = &mut message {
            message.stop = Some(if calls.is_empty() {
                rig_core::message::StopReason::Stop
            } else {
                rig_core::message::StopReason::ToolUse
            });
        }
        ModelObservation::new(
            message.into(),
            if calls.is_empty() {
                ModelDecision::Complete
            } else {
                ModelDecision::Tools
            },
        )
    }
}
#[async_trait]
impl ToolPlan for Prepared {
    fn execution_mode(&self, call: &ToolCall) -> ExecutionMode {
        if call.function.name.as_str() == "barrier" {
            ExecutionMode::Barrier
        } else {
            ExecutionMode::Concurrent
        }
    }
    async fn execute(&self, call: ToolCall, work: WorkContext) -> Result<ToolObservation> {
        work.admit()?;
        self.harness.work.lock().unwrap().push(work.clone());
        self.harness
            .started_tools
            .lock()
            .unwrap()
            .push(call.function.name.to_string());
        self.harness.calls.fetch_add(1, Ordering::SeqCst);
        self.harness.tool_started.add_permits(1);
        if self.harness.block_tool {
            self.harness.tool_release.acquire().await.unwrap().forget();
        }
        if self.harness.malformed_tool_result {
            return Ok(ToolObservation {
                messages: vec![Message::user("missing correlation").into()],
                new_context: None,
                unknown_effects: vec![],
            });
        }
        Ok(ToolObservation {
            messages: vec![
                Message::User {
                    content: vec![UserContent::ToolResult(call.result(vec![
                        rig_core::message::ToolResultContent::Text(rig_core::message::Text::new(
                            format!("tool settled {}", call.function.name),
                        )),
                    ]))],
                }
                .into(),
            ],
            new_context: self
                .harness
                .unknown_new_context
                .then(|| vec![Message::user("summary must not erase an unknown operation").into()]),
            unknown_effects: if self.harness.unknown_new_context {
                vec![work.work_id.clone()]
            } else {
                vec![]
            },
        })
    }
}
#[async_trait]
impl ToolScope for Arc<Harness> {
    fn domain_identity(&self) -> ToolDomainIdentity {
        self.domain.clone()
    }
    async fn shutdown(&self, _: Instant) -> ShutdownReport {
        self.close_calls.fetch_add(1, Ordering::SeqCst);
        ShutdownReport {
            complete: true,
            ..Default::default()
        }
    }
}
fn input(text: &str) -> InputSubmission {
    InputSubmission::new(vec![UserContent::text(text)])
}
fn bindings(harness: Arc<Harness>, journal: Arc<dyn AgentJournal>) -> RootBindings {
    RootBindings {
        cooperation: Default::default(),
        model: Arc::new(Model(harness.clone())),
        input: Arc::new(IdentityInput),
        tools: Box::new(harness),
        journal,
        initial_context: vec![Message::system("test").into()],
        policy: Arc::new(DefaultPolicy),
    }
}
async fn open(harness: Arc<Harness>) -> (AgentRuntime, AgentHandle, Arc<MemoryJournal>) {
    let runtime = AgentRuntime::new();
    let journal = Arc::new(MemoryJournal::default());
    let agent = runtime
        .open_root("agent".into(), bindings(harness, journal.clone()))
        .await
        .unwrap();
    (runtime, agent, journal)
}
async fn permit(semaphore: &Semaphore) {
    timeout(Duration::from_secs(2), semaphore.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
}
async fn finish(run: &RunHandle) -> RunOutcome {
    timeout(Duration::from_secs(3), run.wait())
        .await
        .unwrap()
        .unwrap()
}
async fn close(agent: &AgentHandle) {
    assert!(
        agent
            .shutdown_until(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
}

#[tokio::test]
async fn stop_is_immediate_but_finished_waits_for_actual_cleanup() {
    let h = Arc::new(Harness {
        block_model: true,
        wait_for_model_cleanup: true,
        ..Default::default()
    });
    let (runtime, agent, _) = open(h.clone()).await;
    let (run, _) = agent
        .start(input("one"), RunLimits::default())
        .await
        .unwrap();
    permit(&h.model_started).await;
    assert_eq!(
        run.request_stop(StopReason::User),
        StopReceipt::AcceptedLocal
    );
    assert_eq!(
        run.request_stop(StopReason::Parent),
        StopReceipt::AlreadyStopping
    );
    assert!(matches!(
        run.stop_until(Instant::now() + Duration::from_millis(10))
            .await,
        StopReport::Pending(_)
    ));
    assert!(matches!(run.snapshot().state, RunState::Draining { .. }));
    assert_eq!(run.snapshot().active_work, 1);
    assert!(
        !agent
            .shutdown_until(Instant::now() + Duration::from_millis(10))
            .await
            .complete
    );
    assert!(runtime.get("agent").is_some());
    h.model_release.add_permits(1);
    assert_eq!(
        finish(&run).await.intent,
        EndIntent::Interrupted(StopReason::User)
    );
    close(&agent).await;
    assert_eq!(h.close_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn steering_cancels_old_attempt_and_keeps_run_identity_and_budget() {
    let h = Arc::new(Harness {
        block_model: true,
        ..Default::default()
    });
    let (_, agent, journal) = open(h.clone()).await;
    let (run, _) = agent
        .start(
            input("first"),
            RunLimits {
                max_steps: 2,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    permit(&h.model_started).await;
    let steering = input("correction");
    let receipt = run.steer(steering.clone()).await.unwrap();
    assert_eq!(receipt.run_id, run.id());
    assert_eq!(run.steer(steering).await.unwrap(), receipt);
    let outcome = finish(&run).await;
    assert_eq!(outcome.intent, EndIntent::Completed);
    assert_eq!(outcome.steps, 2);
    let requests = h.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        serde_json::to_string(&requests[1].messages)
            .unwrap()
            .contains("correction")
    );
    assert_eq!(requests[1].input_watermark, receipt.sequence);
    assert_eq!(journal.facts().iter().filter(|fact| matches!(fact, Fact::InputsApplied { inputs, .. } if inputs.contains(&receipt.input_id))).count(), 1);
    drop(requests);
    close(&agent).await;
}

#[tokio::test]
async fn steering_during_non_cancelable_tool_is_accepted_without_detaching_tool() {
    let h = Arc::new(Harness {
        return_tools: true,
        block_tool: true,
        ..Default::default()
    });
    let (_, agent, _) = open(h.clone()).await;
    let (run, _) = agent
        .start(input("start"), RunLimits::default())
        .await
        .unwrap();
    permit(&h.tool_started).await;
    let receipt = timeout(
        Duration::from_millis(100),
        run.steer(input("change direction")),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(run.snapshot().pending_inputs, 1);
    assert_eq!(h.requests.lock().unwrap().len(), 1);
    h.tool_release.add_permits(1);
    assert_eq!(finish(&run).await.intent, EndIntent::Completed);
    let requests = h.requests.lock().unwrap();
    let context = serde_json::to_string(&requests[1].messages).unwrap();
    assert!(context.find("tool settled").unwrap() < context.find("change direction").unwrap());
    assert_eq!(requests[1].input_watermark, receipt.sequence);
    drop(requests);
    close(&agent).await;
}

struct DelayedJournal {
    memory: MemoryJournal,
    entered: Semaphore,
    release: Semaphore,
    delay_after: AtomicUsize,
}
#[async_trait]
impl AgentJournal for DelayedJournal {
    async fn read_messages(&self, ids: &[String]) -> Result<Vec<RecordedMessage>> {
        self.memory.read_messages(ids).await
    }
    async fn run_exists(&self, id: &str) -> Result<bool> {
        self.memory.run_exists(id).await
    }
    async fn open(&self, id: &str) -> Result<RestoredAgent> {
        self.memory.open(id).await
    }
    async fn resolve(&self, key: &str) -> Result<Option<CommitReceipt>> {
        self.memory.resolve(key).await
    }
    async fn close(&self) -> Result<()> {
        self.memory.close().await
    }
    async fn commit(&self, key: &str, facts: Vec<Fact>) -> Result<CommitReceipt> {
        if facts
            .iter()
            .any(|f| matches!(f, Fact::InputAccepted { .. }))
            && self.delay_after.fetch_add(1, Ordering::SeqCst) > 0
        {
            self.entered.add_permits(1);
            self.release.acquire().await.unwrap().forget();
        }
        self.memory.commit(key, facts).await
    }
}

#[tokio::test]
async fn input_commit_fence_blocks_tool_admission_and_stop_does_not_wait_for_journal() {
    let h = Arc::new(Harness {
        block_model: true,
        return_tools: true,
        ..Default::default()
    });
    let journal = Arc::new(DelayedJournal {
        memory: MemoryJournal::default(),
        entered: Semaphore::new(0),
        release: Semaphore::new(0),
        delay_after: AtomicUsize::new(0),
    });
    let agent = AgentRuntime::new()
        .open_root("agent".into(), bindings(h.clone(), journal.clone()))
        .await
        .unwrap();
    let (run, _) = agent
        .start(input("first"), RunLimits::default())
        .await
        .unwrap();
    permit(&h.model_started).await;
    let submission = {
        let run = run.clone();
        tokio::spawn(async move { run.steer(input("pending")).await })
    };
    permit(&journal.entered).await;
    h.model_release.add_permits(1);
    tokio::task::yield_now().await;
    assert_eq!(
        run.request_stop(StopReason::User),
        StopReceipt::AcceptedLocal
    );
    assert_eq!(h.calls.load(Ordering::SeqCst), 0);
    assert!(matches!(
        run.stop_until(Instant::now() + Duration::from_millis(10))
            .await,
        StopReport::Pending(_)
    ));
    journal.release.add_permits(1);
    let receipt = submission.await.unwrap().unwrap();
    assert_eq!(
        finish(&run).await.intent,
        EndIntent::Interrupted(StopReason::User)
    );
    assert!(journal.memory.facts().iter().any(
        |f| matches!(f, Fact::InputsNotApplied { inputs, .. } if inputs.contains(&receipt.input_id))
    ));
    assert_eq!(h.calls.load(Ordering::SeqCst), 0);
    close(&agent).await;
}

#[tokio::test]
async fn losing_input_waiter_does_not_lose_intake_responsibility() {
    let h = Arc::new(Harness {
        block_model: true,
        ..Default::default()
    });
    let journal = Arc::new(DelayedJournal {
        memory: MemoryJournal::default(),
        entered: Semaphore::new(0),
        release: Semaphore::new(0),
        delay_after: AtomicUsize::new(0),
    });
    let agent = AgentRuntime::new()
        .open_root("agent".into(), bindings(h.clone(), journal.clone()))
        .await
        .unwrap();
    let (run, _) = agent
        .start(input("first"), RunLimits::default())
        .await
        .unwrap();
    permit(&h.model_started).await;
    let waiter = {
        let run = run.clone();
        tokio::spawn(async move { run.steer(input("survives caller")).await })
    };
    permit(&journal.entered).await;
    waiter.abort();
    let _ = waiter.await;
    journal.release.add_permits(1);
    assert_eq!(finish(&run).await.intent, EndIntent::Completed);
    assert!(
        serde_json::to_string(&h.requests.lock().unwrap().last().unwrap().messages)
            .unwrap()
            .contains("survives caller")
    );
    close(&agent).await;
}

#[tokio::test]
async fn late_steering_is_rejected_without_retargeting_or_erasing_draft() {
    let h = Arc::new(Harness::default());
    let (_, agent, _) = open(h).await;
    let (run, receipt) = agent
        .start(input("first"), RunLimits::default())
        .await
        .unwrap();
    finish(&run).await;
    assert_eq!(
        run.steer(input("late")).await.unwrap_err().kind,
        "run_closing"
    );
    assert_eq!(
        run.request_stop(StopReason::User),
        StopReceipt::AlreadyFinished
    );
    assert_eq!(
        run.steer(InputSubmission {
            source: None,
origin: Default::default(),
            effect: Default::default(),
            command_key: receipt.command_key,
            content: vec![UserContent::text("first")]
        })
        .await
        .unwrap()
        .input_id,
        receipt.input_id
    );
    close(&agent).await;
}

#[tokio::test]
async fn default_tool_and_step_limits_never_reset_on_steering() {
    let h = Arc::new(Harness {
        block_model: true,
        ..Default::default()
    });
    let (_, agent, _) = open(h.clone()).await;
    let (run, _) = agent
        .start(
            input("first"),
            RunLimits {
                max_steps: 1,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    permit(&h.model_started).await;
    let receipt = run.steer(input("correction")).await.unwrap();
    let outcome = finish(&run).await;
    assert_eq!(outcome.intent, EndIntent::Limited("max_steps".into()));
    assert_eq!(outcome.steps, 1);
    assert_eq!(h.requests.lock().unwrap().len(), 1);
    assert_eq!(run.snapshot().input_watermark, receipt.sequence);
    close(&agent).await;
}

#[tokio::test]
async fn parent_stop_drains_children_and_rejects_a_different_tool_domain() {
    let h = Arc::new(Harness {
        return_tools: true,
        block_tool: true,
        ..Default::default()
    });
    let (runtime, agent, _) = open(h.clone()).await;
    let (run, _) = agent
        .start(input("parent"), RunLimits::default())
        .await
        .unwrap();
    permit(&h.tool_started).await;
    let parent = h.work.lock().unwrap()[0].clone();
    let alien = runtime
        .open_root(
            "alien".into(),
            bindings(
                Arc::new(Harness::default()),
                Arc::new(MemoryJournal::default()),
            ),
        )
        .await
        .unwrap();
    let error = alien
        .start_helper(input("must reject"), RunLimits::default(), parent.clone())
        .await
        .err()
        .unwrap();
    assert_eq!(error.kind, "tool_inheritance");
    close(&alien).await;
    let child_h = Arc::new(Harness {
        domain: h.domain.clone(),
        block_model: true,
        wait_for_model_cleanup: true,
        ..Default::default()
    });
    let child = runtime
        .open_root(
            "child".into(),
            bindings(child_h.clone(), Arc::new(MemoryJournal::default())),
        )
        .await
        .unwrap();
    let (child_run, _) = child
        .start_helper(input("child"), RunLimits::default(), parent)
        .await
        .unwrap();
    permit(&child_h.model_started).await;
    run.request_stop(StopReason::User);
    h.tool_release.add_permits(1);
    assert!(matches!(
        run.stop_until(Instant::now() + Duration::from_millis(10))
            .await,
        StopReport::Pending(_)
    ));
    child_h.model_release.add_permits(1);
    assert_eq!(
        finish(&child_run).await.intent,
        EndIntent::Interrupted(StopReason::Parent)
    );
    assert_eq!(
        finish(&run).await.intent,
        EndIntent::Interrupted(StopReason::User)
    );
    close(&child).await;
    close(&agent).await;
}

#[tokio::test]
async fn steering_supersedes_the_old_child_branch_without_sending_it_parent_input() {
    let h = Arc::new(Harness {
        return_tools: true,
        block_tool: true,
        ..Default::default()
    });
    let (runtime, agent, _) = open(h.clone()).await;
    let (run, _) = agent
        .start(input("parent"), RunLimits::default())
        .await
        .unwrap();
    permit(&h.tool_started).await;
    let parent = h.work.lock().unwrap()[0].clone();
    let child_h = Arc::new(Harness {
        domain: h.domain.clone(),
        block_model: true,
        ..Default::default()
    });
    let child = runtime
        .open_root(
            "child".into(),
            bindings(child_h.clone(), Arc::new(MemoryJournal::default())),
        )
        .await
        .unwrap();
    let (child_run, _) = child
        .start_helper(input("child task"), RunLimits::default(), parent)
        .await
        .unwrap();
    permit(&child_h.model_started).await;
    run.steer(input("parent correction")).await.unwrap();
    assert_eq!(
        finish(&child_run).await.intent,
        EndIntent::Interrupted(StopReason::Superseded)
    );
    h.tool_release.add_permits(1);
    assert_eq!(finish(&run).await.intent, EndIntent::Completed);
    assert!(
        !serde_json::to_string(&child_h.requests.lock().unwrap()[0].messages)
            .unwrap()
            .contains("parent correction")
    );
    close(&child).await;
    close(&agent).await;
}

#[tokio::test]
async fn concurrent_inputs_follow_journal_commit_order_and_apply_once() {
    let h = Arc::new(Harness {
        block_model: true,
        ..Default::default()
    });
    let journal = Arc::new(DelayedJournal {
        memory: MemoryJournal::default(),
        entered: Semaphore::new(0),
        release: Semaphore::new(0),
        delay_after: AtomicUsize::new(0),
    });
    let agent = AgentRuntime::new()
        .open_root("agent".into(), bindings(h.clone(), journal.clone()))
        .await
        .unwrap();
    let (run, _) = agent
        .start(input("first"), RunLimits::default())
        .await
        .unwrap();
    permit(&h.model_started).await;
    let one = {
        let run = run.clone();
        tokio::spawn(async move { run.steer(input("ordered one")).await.unwrap() })
    };
    permit(&journal.entered).await;
    let two = {
        let run = run.clone();
        tokio::spawn(async move { run.steer(input("ordered two")).await.unwrap() })
    };
    // Both intakes reserve the fence before the first commit is released.
    while run.snapshot().pending_inputs < 2 {
        tokio::task::yield_now().await;
    }
    journal.release.add_permits(1);
    permit(&journal.entered).await;
    assert_eq!(h.requests.lock().unwrap().len(), 1);
    journal.release.add_permits(1);
    let a = one.await.unwrap();
    let b = two.await.unwrap();
    assert!(a.sequence < b.sequence);
    finish(&run).await;
    let requests = h.requests.lock().unwrap();
    let messages = serde_json::to_string(&requests.last().unwrap().messages).unwrap();
    assert!(messages.find("ordered one").unwrap() < messages.find("ordered two").unwrap());
    drop(requests);
    for id in [a.input_id, b.input_id] {
        assert_eq!(
            journal
                .memory
                .facts()
                .iter()
                .filter(|f| matches!(f, Fact::InputsApplied { inputs, .. } if inputs.contains(&id)))
                .count(),
            1
        );
    }
    close(&agent).await;
}

struct UncertainJournal {
    memory: MemoryJournal,
    ambiguities: AtomicUsize,
}
#[async_trait]
impl AgentJournal for UncertainJournal {
    async fn read_messages(&self, ids: &[String]) -> Result<Vec<RecordedMessage>> {
        self.memory.read_messages(ids).await
    }
    async fn run_exists(&self, id: &str) -> Result<bool> {
        self.memory.run_exists(id).await
    }
    async fn open(&self, id: &str) -> Result<RestoredAgent> {
        self.memory.open(id).await
    }
    async fn close(&self) -> Result<()> {
        self.memory.close().await
    }
    async fn resolve(&self, key: &str) -> Result<Option<CommitReceipt>> {
        self.memory.resolve(key).await
    }
    async fn commit(&self, key: &str, facts: Vec<Fact>) -> Result<CommitReceipt> {
        let receipt = self.memory.commit(key, facts).await?;
        self.ambiguities.fetch_add(1, Ordering::SeqCst);
        // Every commit succeeds durably but its acknowledgment is lost.
        Err(RuntimeError::new(
            "commit_unknown",
            format!("lost acknowledgment {}", receipt.sequence),
        ))
    }
}
#[tokio::test]
async fn ambiguous_commits_resolve_the_same_key_without_replaying_external_work() {
    let h = Arc::new(Harness {
        return_tools: true,
        ..Default::default()
    });
    let journal = Arc::new(UncertainJournal {
        memory: MemoryJournal::default(),
        ambiguities: AtomicUsize::new(0),
    });
    let agent = AgentRuntime::new()
        .open_root("agent".into(), bindings(h.clone(), journal.clone()))
        .await
        .unwrap();
    let (run, _) = agent
        .start(input("first"), RunLimits::default())
        .await
        .unwrap();
    assert_eq!(finish(&run).await.intent, EndIntent::Completed);
    assert_eq!(h.calls.load(Ordering::SeqCst), 1);
    assert_eq!(h.requests.lock().unwrap().len(), 2);
    assert!(journal.ambiguities.load(Ordering::SeqCst) > 5);
    close(&agent).await;
}

#[tokio::test]
async fn input_key_cannot_be_reused_with_different_content() {
    let h = Arc::new(Harness {
        block_model: true,
        ..Default::default()
    });
    let (_, agent, _) = open(h.clone()).await;
    let submission = input("first");
    let (run, receipt) = agent.start(submission, RunLimits::default()).await.unwrap();
    permit(&h.model_started).await;
    assert_eq!(
        run.steer(InputSubmission {
            source: None,
origin: Default::default(),
            effect: Default::default(),
            command_key: receipt.command_key,
            content: vec![UserContent::text("different")]
        })
        .await
        .unwrap_err()
        .kind,
        "command_conflict"
    );
    run.request_stop(StopReason::User);
    finish(&run).await;
    close(&agent).await;
}

#[tokio::test]
async fn completion_racing_steering_has_only_applied_or_explicitly_rejected_inputs() {
    for _ in 0..64 {
        let h = Arc::new(Harness {
            block_model: true,
            ..Default::default()
        });
        let (_, agent, journal) = open(h.clone()).await;
        let (run, _) = agent
            .start(input("first"), RunLimits::default())
            .await
            .unwrap();
        permit(&h.model_started).await;
        let steering = {
            let run = run.clone();
            tokio::spawn(async move { run.steer(input("racing")).await })
        };
        h.model_release.add_permits(1);
        let result = steering.await.unwrap();
        assert_eq!(finish(&run).await.intent, EndIntent::Completed);
        match result {
            Ok(receipt) => assert!(journal.facts().iter().any(|f| matches!(f, Fact::InputsApplied { inputs, .. } if inputs.contains(&receipt.input_id)))),
            Err(error) => assert_eq!(error.kind, "run_closing"),
        }
        assert_eq!(
            journal
                .facts()
                .iter()
                .filter(|f| matches!(f, Fact::RunFinished { .. }))
                .count(),
            1
        );
        close(&agent).await;
    }
}

#[tokio::test]
async fn explicit_queue_has_a_distinct_budget_and_can_be_cancelled_before_dispatch() {
    let h = Arc::new(Harness {
        block_model: true,
        ..Default::default()
    });
    let (_, agent, journal) = open(h.clone()).await;
    let (first, _) = agent
        .start(input("active"), RunLimits::default())
        .await
        .unwrap();
    permit(&h.model_started).await;
    let (queued, receipt) = agent
        .enqueue(input("separate queued task"), RunLimits::default())
        .await
        .unwrap();
    assert_ne!(first.id(), queued.id());
    assert!(matches!(queued.snapshot().state, RunState::Queued));
    queued.request_stop(StopReason::User);
    first.request_stop(StopReason::User);
    finish(&first).await;
    assert_eq!(
        finish(&queued).await.intent,
        EndIntent::Interrupted(StopReason::User)
    );
    assert_eq!(h.requests.lock().unwrap().len(), 1);
    assert!(journal.facts().iter().any(
        |f| matches!(f, Fact::InputsNotApplied { inputs, .. } if inputs.contains(&receipt.input_id))
    ));
    close(&agent).await;
}

#[tokio::test]
async fn interrupted_journal_intake_is_owned_even_when_start_waiter_is_dropped() {
    let h = Arc::new(Harness::default());
    let journal = Arc::new(DelayedJournal {
        memory: MemoryJournal::default(),
        entered: Semaphore::new(0),
        release: Semaphore::new(0),
        delay_after: AtomicUsize::new(1),
    });
    let agent = AgentRuntime::new()
        .open_root("agent".into(), bindings(h.clone(), journal.clone()))
        .await
        .unwrap();
    let start = {
        let agent = agent.clone();
        tokio::spawn(async move {
            agent
                .start(input("owned admission"), RunLimits::default())
                .await
        })
    };
    permit(&journal.entered).await;
    start.abort();
    let _ = start.await;
    let run = agent.current_run().unwrap();
    assert!(
        !agent
            .shutdown_until(Instant::now() + Duration::from_millis(10))
            .await
            .complete
    );
    journal.release.add_permits(1);
    assert_eq!(
        finish(&run).await.intent,
        EndIntent::Interrupted(StopReason::Shutdown)
    );
    assert!(h.requests.lock().unwrap().is_empty());
    close(&agent).await;
}

#[tokio::test]
async fn the_production_scheduler_enforces_parallel_limits_barriers_and_result_order() {
    let h = Arc::new(Harness {
        return_tools: true,
        multiple_tools: true,
        block_tool: true,
        ..Default::default()
    });
    let (_, agent, _) = open(h.clone()).await;
    let (run, _) = agent
        .start(
            input("ordered batch"),
            RunLimits {
                max_parallel_tools: 2,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    permit(&h.tool_started).await;
    permit(&h.tool_started).await;
    assert_eq!(*h.started_tools.lock().unwrap(), ["a", "b"]);
    h.tool_release.add_permits(2);
    permit(&h.tool_started).await;
    assert_eq!(*h.started_tools.lock().unwrap(), ["a", "b", "barrier"]);
    h.tool_release.add_permits(1);
    permit(&h.tool_started).await;
    permit(&h.tool_started).await;
    assert_eq!(
        *h.started_tools.lock().unwrap(),
        ["a", "b", "barrier", "c", "d"]
    );
    h.tool_release.add_permits(2);
    assert_eq!(finish(&run).await.intent, EndIntent::Completed);
    let requests = h.requests.lock().unwrap();
    let context = serde_json::to_string(&requests.last().unwrap().messages).unwrap();
    let positions = [
        "tool settled a",
        "tool settled b",
        "tool settled barrier",
        "tool settled c",
        "tool settled d",
    ]
    .map(|text| context.find(text).unwrap());
    assert!(positions.windows(2).all(|window| window[0] < window[1]));
    drop(requests);
    close(&agent).await;
}

#[tokio::test]
async fn slow_policy_and_a_held_observer_snapshot_do_not_block_stop_control() {
    struct BlockingPolicy {
        entered: Arc<Semaphore>,
        release: Mutex<std::sync::mpsc::Receiver<()>>,
    }
    impl AgentPolicy for BlockingPolicy {
        fn decide(&self, _: &ModelObservation, _: &ContextSnapshot) -> PolicyDecision {
            self.entered.add_permits(1);
            self.release.lock().unwrap().recv().unwrap();
            PolicyDecision::Proceed
        }
    }
    let h = Arc::new(Harness::default());
    let entered = Arc::new(Semaphore::new(0));
    let (send, receive) = std::sync::mpsc::channel();
    let mut ports = bindings(h, Arc::new(MemoryJournal::default()));
    ports.policy = Arc::new(BlockingPolicy {
        entered: entered.clone(),
        release: Mutex::new(receive),
    });
    let runtime = AgentRuntime::new();
    let agent = runtime.open_root("agent".into(), ports).await.unwrap();
    let (run, _) = agent
        .start(input("policy"), RunLimits::default())
        .await
        .unwrap();
    permit(&entered).await;
    let subscription = run.subscribe();
    let _held_across_await = subscription.snapshot();
    assert_eq!(
        run.request_stop(StopReason::User),
        StopReceipt::AcceptedLocal
    );
    assert!(matches!(
        run.stop_until(Instant::now() + Duration::from_millis(10))
            .await,
        StopReport::Pending(_)
    ));
    send.send(()).unwrap();
    assert_eq!(
        finish(&run).await.intent,
        EndIntent::Interrupted(StopReason::User)
    );
    assert!(
        runtime
            .shutdown_until(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
    assert!(
        runtime
            .open_root(
                "another".into(),
                bindings(
                    Arc::new(Harness::default()),
                    Arc::new(MemoryJournal::default())
                )
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_policy_can_reject_but_never_rewrite_a_model_turn_or_execute_its_calls() {
    struct RejectPolicy;
    impl AgentPolicy for RejectPolicy {
        fn decide(&self, _: &ModelObservation, _: &ContextSnapshot) -> PolicyDecision {
            PolicyDecision::Reject(Failure {
                kind: "policy_failure".into(),
                message: "rejected".into(),
            })
        }
    }
    let h = Arc::new(Harness {
        return_tools: true,
        ..Default::default()
    });
    let mut ports = bindings(h.clone(), Arc::new(MemoryJournal::default()));
    ports.policy = Arc::new(RejectPolicy);
    let agent = AgentRuntime::new()
        .open_root("agent".into(), ports)
        .await
        .unwrap();
    let (run, _) = agent
        .start(input("never execute"), RunLimits::default())
        .await
        .unwrap();
    assert!(
        matches!(finish(&run).await.intent, EndIntent::Failed(Failure { kind, .. }) if kind=="policy_failure")
    );
    assert_eq!(h.calls.load(Ordering::SeqCst), 0);
    close(&agent).await;
}

struct AdoptionRaceJournal {
    memory: MemoryJournal,
    lookups: AtomicUsize,
    accept_entered: Semaphore,
    accept_release: Semaphore,
    retry_entered: Semaphore,
    retry_release: Semaphore,
    adoption_entered: Semaphore,
    adoption_release: Semaphore,
}

impl Default for AdoptionRaceJournal {
    fn default() -> Self {
        Self {
            memory: MemoryJournal::default(),
            lookups: AtomicUsize::new(0),
            accept_entered: Semaphore::new(0),
            accept_release: Semaphore::new(0),
            retry_entered: Semaphore::new(0),
            retry_release: Semaphore::new(0),
            adoption_entered: Semaphore::new(0),
            adoption_release: Semaphore::new(0),
        }
    }
}

#[async_trait]
impl AgentJournal for AdoptionRaceJournal {
    async fn read_messages(&self, ids: &[String]) -> Result<Vec<RecordedMessage>> {
        self.memory.read_messages(ids).await
    }
    async fn run_exists(&self, id: &str) -> Result<bool> {
        self.memory.run_exists(id).await
    }
    async fn open(&self, id: &str) -> Result<RestoredAgent> {
        self.memory.open(id).await
    }
    async fn close(&self) -> Result<()> {
        self.memory.close().await
    }
    async fn resolve(&self, key: &str) -> Result<Option<CommitReceipt>> {
        let result = self.memory.resolve(key).await?;
        // Two initial lookups precede acceptance. A concurrent retry observes
        // the same absence, but resumes only after adoption has begun.
        if key.starts_with("input:") && self.lookups.fetch_add(1, Ordering::SeqCst) == 2 {
            self.retry_entered.add_permits(1);
            self.retry_release.acquire().await.unwrap().forget();
        }
        Ok(result)
    }
    async fn commit(&self, key: &str, facts: Vec<Fact>) -> Result<CommitReceipt> {
        if facts
            .iter()
            .any(|fact| matches!(fact, Fact::InputAccepted { .. }))
            && self.memory.resolve(key).await?.is_none()
        {
            self.accept_entered.add_permits(1);
            self.accept_release.acquire().await.unwrap().forget();
        }
        if facts
            .iter()
            .any(|fact| matches!(fact, Fact::InputsApplied { .. }))
        {
            self.adoption_entered.add_permits(1);
            self.adoption_release.acquire().await.unwrap().forget();
        }
        self.memory.commit(key, facts).await
    }
}

#[tokio::test]
async fn retry_during_unconfirmed_adoption_does_not_enqueue_or_apply_the_input_twice() {
    let h = Arc::new(Harness::default());
    let journal = Arc::new(AdoptionRaceJournal::default());
    let agent = AgentRuntime::new()
        .open_root("agent".into(), bindings(h.clone(), journal.clone()))
        .await
        .unwrap();
    let submission = input("only once");
    let start = {
        let agent = agent.clone();
        let submission = submission.clone();
        tokio::spawn(async move {
            agent
                .start(
                    submission,
                    RunLimits {
                        max_steps: 1,
                        ..Default::default()
                    },
                )
                .await
        })
    };
    permit(&journal.accept_entered).await;
    let run = agent.current_run().unwrap();
    let retry = {
        let run = run.clone();
        tokio::spawn(async move { run.steer(submission).await })
    };
    permit(&journal.retry_entered).await;
    journal.accept_release.add_permits(1);
    let (_, original) = start.await.unwrap().unwrap();
    permit(&journal.adoption_entered).await;
    journal.retry_release.add_permits(1);
    let duplicate = retry.await.unwrap().unwrap();
    assert_eq!(duplicate.input_id, original.input_id);
    journal.adoption_release.add_permits(1);
    assert_eq!(finish(&run).await.intent, EndIntent::Completed);
    let requests = h.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].messages.len(), 2); // System + one adopted user message.
    drop(requests);
    let adoptions = journal.memory.facts().into_iter().filter(|fact| {
        matches!(fact, Fact::InputsApplied { inputs, .. } if inputs.contains(&original.input_id))
    }).count();
    assert_eq!(adoptions, 1);
    close(&agent).await;
}

#[tokio::test]
async fn input_and_task_backlogs_are_bounded_without_blocking_stop_or_receipt_retries() {
    let h = Arc::new(Harness {
        return_tools: true,
        block_tool: true,
        ..Default::default()
    });
    let (_, agent, _) = open(h.clone()).await;
    let (run, _) = agent
        .start(input("active"), RunLimits::default())
        .await
        .unwrap();
    permit(&h.tool_started).await;
    let first = input("pending-0");
    let accepted = run.steer(first.clone()).await.unwrap();
    for index in 1..MAX_PENDING_INPUTS {
        run.steer(input(&format!("pending-{index}"))).await.unwrap();
    }
    assert_eq!(run.snapshot().pending_inputs, MAX_PENDING_INPUTS);
    assert_eq!(
        run.steer(input("over capacity")).await.unwrap_err().kind,
        "input_capacity"
    );
    assert_eq!(run.steer(first).await.unwrap().input_id, accepted.input_id);
    for index in 1..MAX_UNFINISHED_RUNS {
        agent
            .enqueue(input(&format!("queued-{index}")), RunLimits::default())
            .await
            .unwrap();
    }
    assert_eq!(
        agent
            .enqueue(input("one too many"), RunLimits::default())
            .await
            .err()
            .unwrap()
            .kind,
        "run_capacity"
    );
    assert!(
        !agent
            .shutdown_until(Instant::now() + Duration::from_millis(10))
            .await
            .complete
    );
    h.tool_release.add_permits(1);
    close(&agent).await;
    assert_eq!(
        finish(&run).await.intent,
        EndIntent::Interrupted(StopReason::Shutdown)
    );
    assert_eq!(h.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn completed_run_index_is_bounded_but_old_handles_and_persisted_id_uniqueness_survive() {
    let (_, agent, _) = open(Arc::new(Harness::default())).await;
    let original = input("first");
    let (old, _) = agent
        .start_with_id("run-0".into(), original.clone(), RunLimits::default())
        .await
        .unwrap();
    finish(&old).await;
    for index in 1..=RETAINED_FINISHED_RUNS + 1 {
        let (run, _) = agent
            .start_with_id(format!("run-{index}"), input("next"), RunLimits::default())
            .await
            .unwrap();
        finish(&run).await;
    }
    assert!(agent.run("run-0").is_none());
    assert_eq!(
        old.request_stop(StopReason::User),
        StopReceipt::AlreadyFinished
    );
    assert_eq!(finish(&old).await.intent, EndIntent::Completed);
    assert_eq!(
        agent
            .start_with_id("run-0".into(), input("new input"), RunLimits::default())
            .await
            .err()
            .unwrap()
            .kind,
        "run_conflict"
    );
    assert_eq!(
        agent
            .start(original, RunLimits::default())
            .await
            .err()
            .unwrap()
            .kind,
        "run_recovered"
    );
    close(&agent).await;
}

#[tokio::test]
async fn malformed_tool_settlement_is_recorded_as_unknown_without_replaying_or_continuing() {
    let h = Arc::new(Harness {
        return_tools: true,
        malformed_tool_result: true,
        ..Default::default()
    });
    let (_runtime, agent, journal) = open(h.clone()).await;
    let (run, _) = agent
        .start(input("malformed host"), RunLimits::default())
        .await
        .unwrap();
    let outcome = finish(&run).await;
    assert!(
        matches!(outcome.intent,EndIntent::Failed(Failure{kind,..}) if kind=="external_outcome_unknown")
    );
    assert_eq!(outcome.unknown_effects.len(), 1);
    assert_eq!(h.calls.load(Ordering::SeqCst), 1);
    assert_eq!(h.requests.lock().unwrap().len(), 1);
    let tool_settlements = journal
        .facts()
        .into_iter()
        .filter_map(|fact| match fact {
            Fact::WorkSettled { observation, .. } => {
                serde_json::from_value::<ToolObservation>(observation).ok()
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(tool_settlements.len(), 1);
    assert_eq!(tool_settlements[0].messages.len(), 1);
    assert!(
        matches!(&tool_settlements[0].messages[0].message,Message::User{content} if matches!(&content[0],UserContent::ToolResult(result) if result.is_error))
    );
    close(&agent).await;
}

#[tokio::test]
async fn new_context_cannot_hide_an_unknown_effect_or_restart_reasoning() {
    let h = Arc::new(Harness {
        return_tools: true,
        unknown_new_context: true,
        ..Default::default()
    });
    let (_runtime, agent, journal) = open(h.clone()).await;
    let (run, _) = agent
        .start(input("unknown with new context"), RunLimits::default())
        .await
        .unwrap();
    let outcome = finish(&run).await;
    assert!(
        matches!(outcome.intent,EndIntent::Failed(Failure{kind,..}) if kind=="external_outcome_unknown")
    );
    assert_eq!(h.requests.lock().unwrap().len(), 1);
    assert_eq!(outcome.unknown_effects.len(), 1);
    assert!(
        !journal
            .facts()
            .iter()
            .any(|fact| matches!(fact, Fact::MessagesApplied { reset: true, .. }))
    );
    close(&agent).await;
}

#[tokio::test]
async fn incomplete_argument_objects_produce_a_result_without_invoking_the_host() {
    let h = Arc::new(Harness {
        return_tools: true,
        invalid_arguments: true,
        ..Default::default()
    });
    let (_runtime, agent, _journal) = open(h.clone()).await;
    let (run, _) = agent
        .start(input("invalid arguments"), RunLimits::default())
        .await
        .unwrap();
    assert_eq!(finish(&run).await.intent, EndIntent::Completed);
    assert_eq!(h.calls.load(Ordering::SeqCst), 0);
    let requests = h.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].messages.iter().any(|message|matches!(&message.message,Message::User{content} if content.iter().any(|part|matches!(part,UserContent::ToolResult(result) if result.is_error)))));
    drop(requests);
    close(&agent).await;
}

#[tokio::test]
async fn model_unknown_effects_override_a_retryable_label() {
    let h = Arc::new(Harness {
        model_unknown: true,
        ..Default::default()
    });
    let (_runtime, agent, _journal) = open(h.clone()).await;
    let (run, _) = agent
        .start(input("uncertain provider operation"), RunLimits::default())
        .await
        .unwrap();
    let outcome = finish(&run).await;
    assert!(matches!(outcome.intent, EndIntent::Failed(_)));
    assert_eq!(outcome.unknown_effects.len(), 1);
    assert_eq!(h.requests.lock().unwrap().len(), 1);
    close(&agent).await;
}

#[tokio::test]
async fn an_unknown_result_closes_admission_before_later_tool_batches() {
    let h = Arc::new(Harness {
        return_tools: true,
        multiple_tools: true,
        unknown_new_context: true,
        ..Default::default()
    });
    let (_runtime, agent, _journal) = open(h.clone()).await;
    let (run, _) = agent
        .start(
            input("unknown before a dependent barrier"),
            RunLimits::default(),
        )
        .await
        .unwrap();
    let outcome = finish(&run).await;
    assert!(matches!(outcome.intent, EndIntent::Failed(_)));
    assert!(
        !h.started_tools
            .lock()
            .unwrap()
            .iter()
            .any(|name| matches!(name.as_str(), "barrier" | "c" | "d"))
    );
    assert!(h.calls.load(Ordering::SeqCst) <= 2);
    close(&agent).await;
}

#[tokio::test]
async fn invalid_limits_are_rejected_before_accepting_a_run_or_requesting_a_model() {
    let h = Arc::new(Harness {
        return_tools: true,
        multiple_tools: true,
        block_tool: true,
        ..Default::default()
    });
    let (_runtime, agent, _journal) = open(h.clone()).await;
    let rejected = agent
        .start(
            input("serialize"),
            RunLimits {
                max_parallel_tools: 0,
                ..Default::default()
            },
        )
        .await;
    assert!(matches!(rejected, Err(RuntimeError { kind, .. }) if kind=="limits"));
    assert!(h.requests.lock().unwrap().is_empty());
    assert_eq!(h.calls.load(Ordering::SeqCst), 0);
    close(&agent).await;
}

mod cooperation;
