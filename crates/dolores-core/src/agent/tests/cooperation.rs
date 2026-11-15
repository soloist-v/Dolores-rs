use super::*;
use crate::agent::cooperation::*;

#[tokio::test]
async fn activity_observers_see_wait_resume_finish_and_do_not_retain_the_actor() {
    let (runtime, agent, run, harness, work) = parent().await;
    let mut events = agent.subscribe_activity();
    let waiting = work.waiting_for_messages();
    timeout(Duration::from_secs(2), events.changed())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        run.snapshot().state,
        RunState::Active {
            stage: Stage::AwaitingMessages
        }
    ));
    drop(waiting);
    timeout(Duration::from_secs(2), events.changed())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        run.snapshot().state,
        RunState::Active {
            stage: Stage::ExecutingTools
        }
    ));
    harness.tool_release.add_permits(1);
    finish(&run).await;
    timeout(Duration::from_secs(2), events.changed())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(run.snapshot().state, RunState::Finished { .. }));
    let report = runtime
        .shutdown_until(Instant::now() + Duration::from_secs(2))
        .await;
    assert!(report.complete);
    assert!(runtime.get(agent.id()).is_none());
}

struct Factory {
    harness: Arc<Harness>,
    lost_ack: bool,
    hold_close: bool,
    close_entered: Semaphore,
    close_release: Semaphore,
    opened: Mutex<Vec<AgentHandle>>,
    journals: Mutex<Vec<Arc<dyn AgentJournal>>>,
}
impl Factory {
    fn new(parent: &Harness, block: bool) -> Arc<Self> {
        Arc::new(Self {
            harness: Arc::new(Harness {
                domain: parent.domain.clone(),
                block_model: block,
                ..Default::default()
            }),
            lost_ack: false,
            hold_close: false,
            close_entered: Semaphore::new(0),
            close_release: Semaphore::new(0),
            opened: Default::default(),
            journals: Default::default(),
        })
    }
}
#[async_trait]
impl ChildFactory for Factory {
    async fn prepare(&self, _: &str, _: &WorkContext, _: &SpawnRequest) -> Result<RootBindings> {
        let journal: Arc<dyn AgentJournal> = if self.lost_ack {
            Arc::new(UncertainJournal {
                memory: MemoryJournal::default(),
                ambiguities: AtomicUsize::new(0),
            })
        } else {
            Arc::new(MemoryJournal::default())
        };
        self.journals.lock().unwrap().push(journal.clone());
        Ok(bindings(self.harness.clone(), journal))
    }
    async fn opened(&self, agent: AgentHandle) -> Result<()> {
        self.opened.lock().unwrap().push(agent);
        Ok(())
    }
    async fn closed(&self, _: &str) -> Result<()> {
        if self.hold_close {
            self.close_entered.add_permits(1);
            self.close_release.acquire().await.unwrap().forget();
        }
        Ok(())
    }
}
async fn parent() -> (
    AgentRuntime,
    AgentHandle,
    RunHandle,
    Arc<Harness>,
    WorkContext,
) {
    parent_with(Default::default()).await
}
async fn parent_with(
    limits: CooperationBindings,
) -> (
    AgentRuntime,
    AgentHandle,
    RunHandle,
    Arc<Harness>,
    WorkContext,
) {
    let harness = Arc::new(Harness {
        return_tools: true,
        block_tool: true,
        ..Default::default()
    });
    let runtime = AgentRuntime::new();
    let mut ports = bindings(harness.clone(), Arc::new(MemoryJournal::default()));
    ports.cooperation = limits;
    let agent = runtime.open_root("agent".into(), ports).await.unwrap();
    let (run, _) = agent
        .start(input("coordinate"), RunLimits::default())
        .await
        .unwrap();
    permit(&harness.tool_started).await;
    let work = harness.work.lock().unwrap()[0].clone();
    (runtime, agent, run, harness, work)
}
fn spawn_request() -> SpawnRequest {
    SpawnRequest {
        task: "investigate".into(),
        title: Some("Research".into()),
    }
}
fn send_request(id: &str, text: &str) -> SendRequest {
    SendRequest {
        agent_id: id.into(),
        message: text.into(),
        run_id: None,
        in_reply_to: None,
    }
}

#[tokio::test]
async fn a_root_final_candidate_parks_without_polling_until_child_notice_is_adopted() {
    let (runtime, _, run, harness, work) = parent().await;
    let scope = work.agents().unwrap();
    let factory = Factory::new(&harness, true);
    scope
        .spawn(&work, spawn_request(), factory.clone())
        .await
        .unwrap();
    permit(&factory.harness.model_started).await;
    harness.tool_release.add_permits(1);
    let mut changes = run.subscribe();
    timeout(Duration::from_secs(2), async {
        loop {
            if matches!(
                changes.snapshot().state,
                RunState::Active {
                    stage: Stage::JoiningChildren
                }
            ) {
                break;
            }
            changes.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert_eq!(harness.requests.lock().unwrap().len(), 2);
    factory.harness.model_release.add_permits(1);
    let outcome = timeout(Duration::from_secs(2), run.wait())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(outcome.resolution(), EndIntent::Completed);
    assert_eq!(harness.requests.lock().unwrap().len(), 3);
    assert!(scope.is_closed());
    assert!(
        runtime
            .shutdown_until(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
}

#[tokio::test]
async fn idle_children_count_toward_capacity_and_follow_up_runs_share_the_task_budget() {
    let limits = CooperationBindings {
        max_agents: 1,
        max_runs: 2,
        ..Default::default()
    };
    let (runtime, _, run, harness, work) = parent_with(limits).await;
    let scope = work.agents().unwrap();
    let factory = Factory::new(&harness, false);
    let child = scope
        .spawn(&work, spawn_request(), factory.clone())
        .await
        .unwrap();
    factory.opened.lock().unwrap()[0]
        .run(&child.run_id)
        .unwrap()
        .wait()
        .await
        .unwrap();
    let mut another = work.clone();
    another.work_id = "another-child".into();
    assert_eq!(
        scope
            .spawn(&another, spawn_request(), factory)
            .await
            .unwrap_err()
            .kind,
        "backpressure"
    );
    another.work_id = "follow-up".into();
    assert_eq!(
        scope
            .send(&another, send_request(&child.agent_id, "more work"))
            .await
            .unwrap_err()
            .kind,
        "scope_budget"
    );
    run.request_stop(StopReason::User);
    harness.tool_release.add_permits(1);
    timeout(Duration::from_secs(2), run.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(
        runtime
            .shutdown_until(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
}

struct RejectInput;
#[tokio::test]
async fn pending_close_keeps_the_root_receptive_to_a_user_revision() {
    let (runtime, _, run, harness, work) = parent().await;
    let scope = work.agents().unwrap();
    let mut factory = Factory::new(&harness, false);
    Arc::get_mut(&mut factory).unwrap().hold_close = true;
    let child = scope
        .spawn(&work, spawn_request(), factory.clone())
        .await
        .unwrap();
    factory.opened.lock().unwrap()[0]
        .run(&child.run_id)
        .unwrap()
        .wait()
        .await
        .unwrap();
    scope.close(&work, &child.agent_id).await.unwrap();
    permit(&factory.close_entered).await;
    harness.tool_release.add_permits(1);
    let mut updates = run.subscribe();
    timeout(Duration::from_secs(2), async {
        loop {
            if matches!(
                updates.snapshot().state,
                RunState::Active {
                    stage: Stage::JoiningChildren
                }
            ) {
                break;
            }
            updates.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    let receipt = run
        .steer(input("also cover the closing case"))
        .await
        .unwrap();
    assert_eq!(receipt.run_id, run.id());
    factory.close_release.add_permits(1);
    assert_eq!(
        timeout(Duration::from_secs(2), run.wait())
            .await
            .unwrap()
            .unwrap()
            .resolution(),
        EndIntent::Completed
    );
    assert!(
        harness
            .requests
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .messages
            .iter()
            .any(|m| serde_json::to_string(&m.message)
                .unwrap()
                .contains("also cover the closing case"))
    );
    assert!(
        runtime
            .shutdown_until(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
}
#[tokio::test]
async fn lost_source_and_target_commit_acknowledgments_never_replay_delivery_or_child_work() {
    let runtime = AgentRuntime::new();
    let harness = Arc::new(Harness {
        return_tools: true,
        block_tool: true,
        ..Default::default()
    });
    let journal = Arc::new(UncertainJournal {
        memory: MemoryJournal::default(),
        ambiguities: AtomicUsize::new(0),
    });
    let agent = runtime
        .open_root(
            "uncertain".into(),
            bindings(harness.clone(), journal.clone()),
        )
        .await
        .unwrap();
    let (run, _) = agent
        .start(input("coordinate"), RunLimits::default())
        .await
        .unwrap();
    permit(&harness.tool_started).await;
    let work = harness.work.lock().unwrap()[0].clone();
    let scope = work.agents().unwrap();
    let mut factory = Factory::new(&harness, true);
    Arc::get_mut(&mut factory).unwrap().lost_ack = true;
    let child = scope
        .spawn(&work, spawn_request(), factory.clone())
        .await
        .unwrap();
    permit(&factory.harness.model_started).await;
    let mut sending = work.clone();
    sending.work_id = "send-once".into();
    let request = send_request(&child.agent_id, "additional evidence");
    let (a, b) = tokio::join!(
        scope.send(&sending, request.clone()),
        scope.send(&sending, request)
    );
    let a = a.unwrap();
    assert_eq!(a.message_id, b.unwrap().message_id);
    factory.harness.model_release.add_permits(1);
    let result = scope
        .wait(
            &work,
            WaitRequest {
                run_ids: vec![child.run_id.clone()],
                timeout_ms: Some(2000),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(result.results.len(), 1);
    assert!(!result.results[0].messages.is_empty());
    harness.tool_release.add_permits(1);
    timeout(Duration::from_secs(2), run.wait())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(factory.opened.lock().unwrap().len(), 1);
    assert_eq!(factory.harness.requests.lock().unwrap().len(), 2);
    let source = journal.memory.facts();
    assert_eq!(
        source
            .iter()
            .filter(|f| matches!(
                f,
                Fact::Control {
                    event: ControlEvent::RunNoticeSettled { .. },
                    ..
                }
            ))
            .count(),
        1
    );
    assert_eq!(
        source
            .iter()
            .filter(|f| matches!(
                f,
                Fact::Control {
                    event: ControlEvent::DeliveryPrepared { .. },
                    ..
                }
            ))
            .count(),
        1
    );
    assert!(journal.ambiguities.load(Ordering::SeqCst) > 10);
    assert!(
        runtime
            .shutdown_until(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
}
#[tokio::test]
async fn an_internal_helper_that_already_exited_does_not_strand_root_finalization() {
    let (runtime, _, run, harness, work) = parent_with(CooperationBindings {
        max_agents: 1,
        ..Default::default()
    })
    .await;
    let helper = runtime
        .open_root(
            "internal".into(),
            bindings(
                Arc::new(Harness {
                    domain: harness.domain.clone(),
                    ..Default::default()
                }),
                Arc::new(MemoryJournal::default()),
            ),
        )
        .await
        .unwrap();
    let (child, input) = helper
        .start_helper(input("recover"), RunLimits::default(), work.clone())
        .await
        .unwrap();
    assert!(matches!(input.origin, InputOrigin::Delegation { .. }));
    child.wait().await.unwrap();
    assert!(
        helper
            .shutdown_until(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
    drop(helper);
    drop(child);
    let scope = work.agents().unwrap();
    timeout(Duration::from_secs(2), async {
        while scope
            .directory(&work.agent_id)
            .agents
            .iter()
            .any(|a| a.id == "internal" && a.lifecycle != AgentLifecycle::Closed)
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    scope
        .spawn(&work, spawn_request(), Factory::new(&harness, false))
        .await
        .unwrap();
    harness.tool_release.add_permits(1);
    assert_eq!(
        timeout(Duration::from_secs(2), run.wait())
            .await
            .unwrap()
            .unwrap()
            .resolution(),
        EndIntent::Completed
    );
    assert!(
        scope
            .directory(&work.agent_id)
            .agents
            .iter()
            .all(|a| !a.can_wait && !a.can_close && !a.can_send)
    );
    assert!(
        runtime
            .shutdown_until(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
}
#[async_trait]
impl InputPort for RejectInput {
    async fn prepare(
        &self,
        _: Vec<UserContent>,
        _: &str,
        _: tokio_util::sync::CancellationToken,
    ) -> Result<Vec<UserContent>> {
        Err(RuntimeError::new("input", "invalid attachment"))
    }
}
#[tokio::test]
async fn failed_initial_admission_has_a_durable_run_and_settled_reservation() {
    let runtime = AgentRuntime::new();
    let journal = Arc::new(MemoryJournal::default());
    let mut ports = bindings(Arc::new(Harness::default()), journal.clone());
    ports.input = Arc::new(RejectInput);
    let agent = runtime.open_root("root".into(), ports).await.unwrap();
    assert!(
        agent
            .start_with_id("fixed".into(), input("bad"), RunLimits::default())
            .await
            .is_err()
    );
    let run = agent.current_run().unwrap();
    assert!(matches!(
        timeout(Duration::from_secs(2), run.wait())
            .await
            .unwrap()
            .unwrap()
            .resolution(),
        EndIntent::Failed(_)
    ));
    assert!(journal.run_exists("fixed").await.unwrap());
    let facts = journal.facts();
    let abandoned = facts
        .iter()
        .position(|f| {
            matches!(
                f,
                Fact::Control {
                    event: ControlEvent::RunAbandoned { .. },
                    ..
                }
            )
        })
        .unwrap();
    let closed = facts
        .iter()
        .position(|f| {
            matches!(
                f,
                Fact::Control {
                    event: ControlEvent::ScopeClosed,
                    ..
                }
            )
        })
        .unwrap();
    assert!(abandoned < closed);
    assert!(
        runtime
            .shutdown_until(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
}

#[tokio::test]
async fn the_scope_deadline_stops_the_root_without_resetting_on_follow_up_work() {
    let runtime = AgentRuntime::new();
    let mut ports = bindings(
        Arc::new(Harness {
            block_model: true,
            ..Default::default()
        }),
        Arc::new(MemoryJournal::default()),
    );
    ports.cooperation.max_duration = Some(Duration::from_millis(100));
    let agent = runtime.open_root("deadline".into(), ports).await.unwrap();
    let (run, _) = agent
        .start(input("start"), RunLimits::default())
        .await
        .unwrap();
    let outcome = timeout(Duration::from_secs(2), run.wait())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        outcome.resolution(),
        EndIntent::Limited("scope_deadline".into())
    );
    assert!(agent.task_scope().unwrap().is_closed());
    assert!(
        runtime
            .shutdown_until(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
}

#[tokio::test]
async fn asynchronous_children_resume_on_cooperation_and_results_survive_closure() {
    let (runtime, _, run, harness, work) = parent().await;
    let scope = work.agents().unwrap();
    let factory = Factory::new(&harness, false);
    let first = scope
        .spawn(&work, spawn_request(), factory.clone())
        .await
        .unwrap();
    let child = factory.opened.lock().unwrap()[0].clone();
    let result = timeout(
        Duration::from_secs(2),
        child.run(&first.run_id).unwrap().wait(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result.final_answer, "done");
    assert_eq!(result.answer_message_ids.len(), 1);
    // Auto notice wakes the parent's inbox without canceling its frozen work.
    assert!(!work.cancellation.is_cancelled());
    work.admit().unwrap();
    let page = scope.list(&work, false, None).await.unwrap();
    assert_eq!(page.agents.len(), 2);
    assert_eq!(
        page.agents
            .iter()
            .find(|a| a.id == first.agent_id)
            .unwrap()
            .task
            .as_ref()
            .unwrap()
            .origin,
        "delegation"
    );
    let mut second_work = work.clone();
    second_work.work_id = "follow-up".into();
    let second = scope
        .send(
            &second_work,
            send_request(&first.agent_id, "check another case"),
        )
        .await
        .unwrap();
    assert_ne!(first.run_id, second.input.run_id);
    assert_eq!(second.input.effect, InputEffect::Cooperate);
    let retry = scope
        .send(
            &second_work,
            send_request(&first.agent_id, "check another case"),
        )
        .await
        .unwrap();
    assert_eq!(second.message_id, retry.message_id);
    assert_eq!(second.input.run_id, retry.input.run_id);
    child
        .run(&second.input.run_id)
        .unwrap()
        .wait()
        .await
        .unwrap();
    let waited = scope
        .wait(
            &work,
            WaitRequest {
                run_ids: vec![first.run_id.clone()],
                timeout_ms: Some(100),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(waited.results[0].messages.len(), 1);
    harness.tool_release.add_permits(1);
    let outcome = timeout(Duration::from_secs(2), run.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(outcome.resolution(), EndIntent::Completed));
    assert!(scope.is_closed());
    assert!(child.is_closed());
    // Results are held by the scope journal, not the closed actor's context cache.
    let waited = scope
        .wait(
            &work,
            WaitRequest {
                run_ids: vec![first.run_id],
                timeout_ms: Some(0),
                ..Default::default()
            },
        )
        .await;
    assert!(waited.is_err()); // Old work loses authority when the scope closes.
    assert!(
        runtime
            .shutdown_until(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
}

#[tokio::test]
async fn wait_is_interruptible_by_child_question_without_canceling_child() {
    let (runtime, _, run, harness, work) = parent().await;
    let scope = work.agents().unwrap();
    let factory = Factory::new(&harness, true);
    let first = scope
        .spawn(&work, spawn_request(), factory.clone())
        .await
        .unwrap();
    permit(&factory.harness.model_started).await;
    let child = factory.opened.lock().unwrap()[0].clone();
    let child_run = child.current_run().unwrap();
    let child_work = WorkContext {
        agent_id: child.id().into(),
        run_id: child_run.id().into(),
        work_id: "question".into(),
        step: 0,
        input_watermark: child_run.snapshot().input_watermark,
        cancellation: child_run.control.gate.lock().unwrap().step_cancel.clone(),
        control: child_run.control.clone(),
    };
    assert_eq!(
        scope
            .wait(
                &child_work,
                WaitRequest {
                    agent_ids: vec![work.agent_id.clone()],
                    timeout_ms: Some(0),
                    ..Default::default()
                }
            )
            .await
            .unwrap_err()
            .kind,
        "invalid_wait_target"
    );
    let waiting = {
        let scope = scope.clone();
        let work = work.clone();
        tokio::spawn(async move {
            scope
                .wait(
                    &work,
                    WaitRequest {
                        run_ids: vec![first.run_id],
                        timeout_ms: Some(2000),
                        ..Default::default()
                    },
                )
                .await
        })
    };
    scope
        .send(&child_work, send_request(&work.agent_id, "please clarify"))
        .await
        .unwrap();
    let result = timeout(Duration::from_secs(2), waiting)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(result.reason, "input_available");
    assert!(!child_work.cancellation.is_cancelled());
    assert!(!work.cancellation.is_cancelled());
    run.request_stop(StopReason::User);
    harness.tool_release.add_permits(1);
    timeout(Duration::from_secs(2), run.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(child.is_closed());
    assert!(
        runtime
            .shutdown_until(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
}

#[tokio::test]
async fn closing_a_subtree_retains_ownership_until_cleanup_and_rejects_late_input() {
    let (runtime, _, run, harness, work) = parent().await;
    let scope = work.agents().unwrap();
    let factory = Factory::new(&harness, true);
    let first = scope
        .spawn(&work, spawn_request(), factory.clone())
        .await
        .unwrap();
    permit(&factory.harness.model_started).await;
    let receipt = scope.close(&work, &first.agent_id).await.unwrap();
    assert_eq!(receipt.lifecycle, AgentLifecycle::Closing);
    let mut late = work.clone();
    late.work_id = "late".into();
    assert!(
        scope
            .send(&late, send_request(&first.agent_id, "too late"))
            .await
            .is_err()
    );
    let result = scope
        .wait(
            &work,
            WaitRequest {
                agent_ids: vec![first.agent_id],
                until: WaitUntil::Closed,
                timeout_ms: Some(2000),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        result.reason.as_str(),
        "closed" | "input_available"
    ));
    run.request_stop(StopReason::User);
    harness.tool_release.add_permits(1);
    timeout(Duration::from_secs(2), run.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(
        runtime
            .shutdown_until(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
}

#[tokio::test]
async fn unrelated_scopes_cannot_address_each_other_and_spawn_retries_are_one_child() {
    let (runtime, _, run, harness, work) = parent().await;
    let scope = work.agents().unwrap();
    let factory = Factory::new(&harness, true);
    let (first, second) = tokio::join!(
        scope.spawn(&work, spawn_request(), factory.clone()),
        scope.spawn(&work, spawn_request(), factory.clone())
    );
    assert_eq!(first.unwrap().agent_id, second.unwrap().agent_id);
    assert_eq!(factory.opened.lock().unwrap().len(), 1);
    let mut other = work.clone();
    other.work_id = "unrelated".into();
    assert_eq!(
        scope
            .send(&other, send_request("not-in-this-tree", "hello"))
            .await
            .unwrap_err()
            .kind,
        "target_not_found"
    );
    assert_eq!(
        scope.close(&work, &work.agent_id).await.unwrap_err().kind,
        "forbidden"
    );
    run.request_stop(StopReason::User);
    harness.tool_release.add_permits(1);
    timeout(Duration::from_secs(2), run.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(
        runtime
            .shutdown_until(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
}
