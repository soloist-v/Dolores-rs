use super::*;
impl TaskScope {
    pub(super) async fn owned(
        &self,
        caller: &WorkContext,
        key: String,
        fingerprint: String,
        execute: impl Future<Output = Result<Reply>> + Send + 'static,
    ) -> Result<Reply> {
        self.validate_caller(caller)?;
        let (operation, start) = {
            let mut s = self.state.lock().unwrap();
            if let Some(op) = s.commands.get(&key) {
                if op.fingerprint != fingerprint {
                    return Err(RuntimeError::new(
                        "command_conflict",
                        "operation key reused with a different payload",
                    ));
                }
                (op.clone(), false)
            } else {
                if s.phase != Phase::Open {
                    return Err(RuntimeError::new("scope_closing", "task scope is closing"));
                }
                if s.nodes
                    .get(&caller.agent_id)
                    .is_none_or(|n| n.lifecycle != AgentLifecycle::Open)
                {
                    return Err(RuntimeError::new("agent_closing", "sender is closing"));
                }
                caller.admit_gate()?;
                let (result, _) = watch::channel(None);
                let op = Arc::new(Operation {
                    fingerprint,
                    result,
                });
                s.commands.insert(key, op.clone());
                s.operations += 1;
                (op, true)
            }
        };
        if start {
            let scope = self.arc();
            let op = operation.clone();
            tokio::spawn(async move {
                use futures_util::FutureExt;
                let result = std::panic::AssertUnwindSafe(execute)
                    .catch_unwind()
                    .await
                    .unwrap_or_else(|_| {
                        Err(RuntimeError::new(
                            "control_panic",
                            "control operation panicked",
                        ))
                    });
                op.result.send_replace(Some(result));
                {
                    let mut s = scope.state.lock().unwrap();
                    s.operations -= 1;
                    s.revision += 1;
                }
                scope.notify();
            });
        }
        let mut result = operation.result.subscribe();
        loop {
            if let Some(done) = result.borrow().clone() {
                return done;
            }
            result
                .changed()
                .await
                .map_err(|_| RuntimeError::new("control_lost", "control supervisor lost"))?;
        }
    }
    pub(super) fn stable_id(&self, kind: &str, key: &str) -> String {
        control_id(&self.id, kind, key)
    }
    pub(crate) async fn deliver(
        &self,
        source: &str,
        key: &str,
        target: &str,
        requested: Option<&str>,
        input: InputSubmission,
    ) -> Result<InputReceipt> {
        let (serial, handle) = {
            let s = self.state.lock().unwrap();
            let node = s.nodes.get(target).ok_or_else(|| {
                RuntimeError::new("target_not_found", "target is not in this task tree")
            })?;
            let handle = node
                .handle
                .as_ref()
                .and_then(WeakAgentHandle::upgrade)
                .ok_or_else(|| {
                    RuntimeError::new("agent_closed", "target has no live controller")
                })?;
            (node.serial.clone(), handle)
        };
        let _serial = serial.lock().await;
        if let Some(receipt) = handle.input_receipt(&input.command_key).await? {
            if receipt.fingerprint != input.fingerprint()
                || requested.is_some_and(|r| r != receipt.run_id)
            {
                return Err(RuntimeError::new(
                    "command_conflict",
                    "delivery already belongs to different input or run",
                ));
            }
            return Ok(receipt);
        }
        let source_journal = {
            let s = self.state.lock().unwrap();
            s.nodes
                .get(source)
                .and_then(|n| n.journal.clone())
                .ok_or_else(|| RuntimeError::new("sender_closed", "source journal unavailable"))?
        };
        commit_confirmed(
            source_journal.as_ref(),
            &format!("delivery:{key}:prepared"),
            vec![Fact::Control {
                scope_id: self.id.clone(),
                event: ControlEvent::DeliveryPrepared {
                    message_id: input.command_key.clone(),
                    target_agent: target.into(),
                    requested_run: requested.map(str::to_owned),
                    input: input.clone(),
                },
            }],
        )
        .await;
        let allowed = {
            let s = self.state.lock().unwrap();
            s.phase == Phase::Open
                && s.nodes
                    .get(target)
                    .is_some_and(|n| n.lifecycle == AgentLifecycle::Open)
        };
        let result = if !allowed {
            Err(RuntimeError::new(
                "agent_closing",
                "target admission is closed",
            ))
        } else if let Some(id) = requested {
            match handle.run(id) {
                Some(run) => run.steer(input).await,
                None => Err(RuntimeError::new(
                    "target_mismatch",
                    "requested run is unavailable",
                )),
            }
        } else if let Some(run) = handle
            .current_run()
            .filter(|r| !matches!(r.snapshot().state, RunState::Finished { .. }))
        {
            let accepted = run.steer(input.clone()).await;
            if accepted
                .as_ref()
                .err()
                .is_some_and(|e| e.kind == "run_closing")
                && target != self.root
            {
                // A final candidate may win the race with a new cooperation
                // message. With no explicit RunId, admit it to the next run of
                // this same actor, after the old run has really settled.
                run.wait().await?;
                handle
                    .start(input, RunLimits::default())
                    .await
                    .map(|(_, receipt)| receipt)
            } else {
                accepted
            }
        } else if target == self.root {
            Err(RuntimeError::new(
                "scope_closing",
                "a message cannot start a new root task",
            ))
        } else {
            handle
                .start(input, RunLimits::default())
                .await
                .map(|(_, receipt)| receipt)
        };
        commit_confirmed(
            source_journal.as_ref(),
            &format!("delivery:{key}:settled"),
            vec![Fact::Control {
                scope_id: self.id.clone(),
                event: ControlEvent::DeliverySettled {
                    message_id: key.into(),
                    receipt: result.as_ref().ok().cloned(),
                    error: result.as_ref().err().map(ToString::to_string),
                },
            }],
        )
        .await;
        result
    }
    pub(crate) async fn finished(&self, agent: &str, run: &RunHandle, outcome: RunOutcome) {
        let (report, parent) = {
            let mut s = self.state.lock().unwrap();
            if let Some(r) = s.runs.get_mut(run.id()) {
                r.outcome = Some(outcome.clone());
            }
            let report = s.runs.get(run.id()).is_some_and(|r| r.notice_pending);
            let parent = s.nodes.get(agent).and_then(|n| n.parent.clone());
            s.revision += 1;
            (report, parent)
        };
        if report {
            if let Some(parent) = parent {
                let key = self.stable_id("notice", run.id());
                let input = InputSubmission {
                    source: None,
command_key: key.clone(),
                    content: vec![rig_core::message::UserContent::text(format!(
                        "Agent {agent} finished run {}: {:?}. Use agent.wait with this run_id to read its complete result.",
                        run.id(),
                        outcome.resolution()
                    ))],
                    origin: InputOrigin::RuntimeNotice {
                        child_agent: agent.into(),
                        child_run: run.id().into(),
                        scope_id: self.id.clone(),
                    },
                    effect: InputEffect::Cooperate,
                };
                let result = self.deliver(agent, &key, &parent, None, input).await;
                self.record(
                    &format!("notice:{}:settled", run.id()),
                    ControlEvent::RunNoticeSettled {
                        agent_id: agent.into(),
                        run_id: run.id().into(),
                        message_id: key,
                        receipt: result.as_ref().ok().cloned(),
                        error: result.as_ref().err().map(ToString::to_string),
                    },
                )
                .await;
                if let Err(error) = result {
                    let must_report = {
                        let s = self.state.lock().unwrap();
                        s.phase == Phase::Open
                            && s.nodes
                                .get(&parent)
                                .is_some_and(|n| n.lifecycle == AgentLifecycle::Open)
                    };
                    if must_report {
                        if let Some(root) = self.root_run.upgrade() {
                            root.control.choose(EndIntent::Failed(Failure {
                                kind: "completion_notice_failed".into(),
                                message: error.to_string(),
                            }));
                        }
                    }
                }
            }
        }
        if let Some(r) = self.state.lock().unwrap().runs.get_mut(run.id()) {
            r.notice_pending = false;
        }
        self.notify();
    }
}
