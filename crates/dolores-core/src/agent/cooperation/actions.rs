use super::*;
#[async_trait::async_trait]
impl AgentControl for TaskScope {
    async fn list(
        &self,
        caller: &WorkContext,
        include_closed: bool,
        cursor: Option<&str>,
    ) -> Result<AgentPage> {
        self.validate_caller(caller)?;
        let s = self.state.lock().unwrap();
        let offset = if let Some(cursor) = cursor {
            let (revision, offset) = cursor
                .split_once(':')
                .ok_or_else(|| RuntimeError::new("cursor", "invalid agent cursor"))?;
            let revision = revision
                .parse::<u64>()
                .map_err(|_| RuntimeError::new("cursor", "invalid cursor revision"))?;
            if revision != s.revision {
                return Err(RuntimeError::new(
                    "cursor_stale",
                    "directory changed; restart listing without a cursor",
                ));
            }
            offset
                .parse::<usize>()
                .map_err(|_| RuntimeError::new("cursor", "invalid cursor offset"))?
        } else {
            0
        };
        let mut agents = s
            .nodes
            .iter()
            .filter(|(_, n)| include_closed || n.lifecycle != AgentLifecycle::Closed)
            .filter_map(|(id, _)| Self::summary(&s, id, &caller.agent_id))
            .skip(offset)
            .take(65)
            .collect::<Vec<_>>();
        let more = agents.len() > 64;
        agents.truncate(64);
        Ok(AgentPage {
            scope_id: self.id.clone(),
            self_id: caller.agent_id.clone(),
            revision: s.revision,
            agents,
            next_cursor: more.then(|| format!("{}:{}", s.revision, offset + 64)),
        })
    }
    async fn spawn(
        &self,
        caller: &WorkContext,
        request: SpawnRequest,
        factory: Arc<dyn ChildFactory>,
    ) -> Result<SpawnReceipt> {
        if request.task.trim().is_empty() {
            return Err(RuntimeError::new(
                "invalid_arguments",
                "task cannot be empty",
            ));
        }
        let key = format!("{}:spawn", caller.work_id);
        let fingerprint = serde_json::to_string(&request).unwrap();
        let scope = self.arc();
        let caller = caller.clone();
        let source = caller.clone();
        let Reply::Spawn(receipt) = self
            .owned(&source, key.clone(), fingerprint, async move {
                caller.admit()?;
                let id = scope.stable_id("agent", &key);
                let title = request
                    .title
                    .clone()
                    .unwrap_or_else(|| request.task.chars().take(64).collect());
                {
                    let mut s = scope.state.lock().unwrap();
                    caller.admit_gate()?;
                    scope.check_child_capacity(&s, &caller.agent_id)?;
                    s.nodes.insert(
                        id.clone(),
                        Node {
                            parent: Some(caller.agent_id.clone()),
                            title: title.clone(),
                            task: None,
                            lifecycle: AgentLifecycle::Opening,
                            handle: None,
                            journal: None,
                            factory: Some(factory.clone()),
                            serial: Arc::new(AsyncMutex::new(())),
                            close_started: false,
                        },
                    );
                    s.revision += 1;
                }
                scope
                    .record(
                        &format!("agent:{id}:reserved"),
                        ControlEvent::AgentReserved {
                            agent_id: id.clone(),
                            parent_id: caller.agent_id.clone(),
                            title,
                            task: request.task.clone(),
                        },
                    )
                    .await;
                use futures_util::FutureExt;
                let prepared =
                    std::panic::AssertUnwindSafe(factory.prepare(&id, &caller, &request))
                        .catch_unwind()
                        .await
                        .unwrap_or_else(|_| {
                            Err(RuntimeError::new(
                                "child_host",
                                "child preparation panicked",
                            ))
                        });
                let result = async {
                    let bindings = prepared?;
                    if !bindings
                        .tools
                        .domain_identity()
                        .same_domain(&caller.control.domain)
                    {
                        let _ = bindings
                            .tools
                            .shutdown(
                                tokio::time::Instant::now() + std::time::Duration::from_secs(5),
                            )
                            .await;
                        return Err(RuntimeError::new(
                            "tool_inheritance",
                            "child factory replaced inherited tool objects",
                        ));
                    }
                    let agent = scope
                        .runtime
                        .upgrade()?
                        .open_root(id.clone(), bindings)
                        .await?;
                    agent.set_membership(scope.clone());
                    {
                        let mut s = scope.state.lock().unwrap();
                        let n = s.nodes.get_mut(&id).unwrap();
                        n.handle = Some(agent.downgrade());
                        n.journal = Some(agent.journal());
                        if n.lifecycle == AgentLifecycle::Opening {
                            n.lifecycle = AgentLifecycle::Open;
                        }
                        s.revision += 1;
                    }
                    scope.notify();
                    std::panic::AssertUnwindSafe(factory.opened(agent.clone()))
                        .catch_unwind()
                        .await
                        .unwrap_or_else(|_| {
                            Err(RuntimeError::new(
                                "child_host",
                                "child publication panicked",
                            ))
                        })?;
                    scope
                        .record(
                            &format!("agent:{id}:opened"),
                            ControlEvent::AgentOpened {
                                agent_id: id.clone(),
                            },
                        )
                        .await;
                    let input = InputSubmission {
                        source: None,
command_key: scope.stable_id("assignment", &key),
                        content: vec![rig_core::message::UserContent::text(request.task.clone())],
                        origin: InputOrigin::Delegation {
                            parent_agent: caller.agent_id.clone(),
                            scope_id: scope.id.clone(),
                        },
                        effect: InputEffect::Cooperate,
                    };
                    let (run, input) = agent.start(input, RunLimits::default()).await?;
                    Ok(Reply::Spawn(SpawnReceipt {
                        scope_id: scope.id.clone(),
                        agent_id: id.clone(),
                        run_id: run.id().into(),
                        input,
                    }))
                }
                .await;
                if result.is_err() {
                    let handle = scope
                        .state
                        .lock()
                        .unwrap()
                        .nodes
                        .get(&id)
                        .and_then(|n| n.handle.as_ref())
                        .and_then(WeakAgentHandle::upgrade);
                    if handle.is_some() {
                        scope.launch_close(&id);
                    } else {
                        while factory.abandon(&id).await.is_err() {
                            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                        }
                        scope
                            .record(
                                &format!("agent:{id}:closed"),
                                ControlEvent::AgentClosed {
                                    agent_id: id.clone(),
                                },
                            )
                            .await;
                        scope
                            .state
                            .lock()
                            .unwrap()
                            .nodes
                            .get_mut(&id)
                            .unwrap()
                            .lifecycle = AgentLifecycle::Closed;
                        scope.notify();
                    }
                }
                result
            })
            .await?
        else {
            unreachable!()
        };
        Ok(receipt)
    }
    async fn send(&self, caller: &WorkContext, request: SendRequest) -> Result<SendReceipt> {
        if request.message.trim().is_empty() || request.message.len() > 65536 {
            return Err(RuntimeError::new(
                "invalid_arguments",
                "message must contain 1..65536 bytes",
            ));
        }
        if request.agent_id == caller.agent_id {
            return Err(RuntimeError::new("forbidden", "send targets another agent"));
        }
        let scope = self.arc();
        let caller = caller.clone();
        let source = caller.clone();
        let key = scope.stable_id(
            "message",
            &format!("{}:{}", caller.work_id, request.agent_id),
        );
        let fingerprint = serde_json::to_string(&request).unwrap();
        let Reply::Send(receipt) = self
            .owned(&source, key.clone(), fingerprint, async move {
                caller.admit()?;
                if let Some(reply) = &request.in_reply_to {
                    if !scope
                        .state
                        .lock()
                        .unwrap()
                        .accepted_messages
                        .contains(reply)
                    {
                        return Err(RuntimeError::new(
                            "invalid_reference",
                            "in_reply_to must reference an accepted message in this scope",
                        ));
                    }
                }

                {
                    let mut s = scope.state.lock().unwrap();
                    if s.total_messages >= scope.limits.max_messages {
                        return Err(RuntimeError::new(
                            "backpressure",
                            "task scope message budget exhausted",
                        ));
                    }
                    s.total_messages += 1;
                }
                let input = InputSubmission {
                    source: None,
command_key: key.clone(),
                    content: vec![rig_core::message::UserContent::text(request.message)],
                    origin: InputOrigin::Agent {
                        sender_agent: caller.agent_id.clone(),
                        sender_run: caller.run_id.clone(),
                        sender_work: caller.work_id.clone(),
                        scope_id: scope.id.clone(),
                        in_reply_to: request.in_reply_to,
                    },
                    effect: InputEffect::Cooperate,
                };
                let receipt = scope
                    .deliver(
                        &caller.agent_id,
                        &key,
                        &request.agent_id,
                        request.run_id.as_deref(),
                        input,
                    )
                    .await?;
                Ok(Reply::Send(SendReceipt {
                    message_id: key,
                    target_agent_id: request.agent_id,
                    input: receipt,
                }))
            })
            .await?
        else {
            unreachable!()
        };
        Ok(receipt)
    }
    async fn wait(&self, caller: &WorkContext, request: WaitRequest) -> Result<WaitResult> {
        self.validate_caller(caller)?;
        caller.admit()?;
        let deadline = tokio::time::Instant::now()
            + std::time::Duration::from_millis(request.timeout_ms.unwrap_or(30000).min(60000));
        let frozen = {
            let s = self.state.lock().unwrap();
            let mut runs = request.run_ids.clone();
            for id in &request.agent_ids {
                if !Self::descendant(&s, &caller.agent_id, id) {
                    return Err(RuntimeError::new(
                        "invalid_wait_target",
                        "wait may only observe descendants",
                    ));
                }
                if let Some(run) = s
                    .nodes
                    .get(id)
                    .and_then(|n| n.handle.as_ref())
                    .and_then(WeakAgentHandle::upgrade)
                    .and_then(|a| a.current_run())
                {
                    runs.push(run.id().into());
                } else if let Some((id, _)) = s.runs.iter().rev().find(|(_, r)| &r.agent == id) {
                    runs.push(id.clone());
                }
            }
            for id in &runs {
                if s.runs
                    .get(id)
                    .is_none_or(|r| !Self::descendant(&s, &caller.agent_id, &r.agent))
                {
                    return Err(RuntimeError::new(
                        "invalid_wait_target",
                        "run is not in caller's descendant tree",
                    ));
                }
            }
            runs.sort();
            runs.dedup();
            runs
        };
        let targets = {
            let s = self.state.lock().unwrap();
            let mut ids = request.agent_ids.clone();
            ids.extend(
                frozen
                    .iter()
                    .filter_map(|id| s.runs.get(id).map(|r| r.agent.clone())),
            );
            ids.sort();
            ids.dedup();
            ids
        };
        if matches!(request.until, WaitUntil::Closed) && targets.is_empty() {
            return Err(RuntimeError::new(
                "invalid_wait_target",
                "until=closed requires a descendant target",
            ));
        }
        let _waiting = caller.waiting_for_messages();
        loop {
            let changed = self.changed.notified();
            let input = caller.control.changed.notified();
            tokio::pin!(changed, input);
            changed.as_mut().enable();
            input.as_mut().enable();
            let (ready, agents) = {
                let s = self.state.lock().unwrap();
                let agents = targets
                    .iter()
                    .filter_map(|id| Self::summary(&s, id, &caller.agent_id))
                    .collect::<Vec<_>>();
                let ready = frozen
                    .iter()
                    .filter_map(|id| s.runs.get(id))
                    .filter_map(|run| {
                        run.outcome.as_ref().map(|o| {
                            (
                                run.agent.clone(),
                                o.clone(),
                                s.nodes.get(&run.agent).and_then(|n| n.journal.clone()),
                            )
                        })
                    })
                    .collect::<Vec<_>>();
                (ready, agents)
            };
            let available = caller.control.gate.lock().unwrap().inbox.len() > 0;
            let closed = matches!(request.until, WaitUntil::Closed)
                && agents.iter().any(|a| a.lifecycle == AgentLifecycle::Closed);
            if available
                || closed
                || (matches!(request.until, WaitUntil::RunFinished) && !ready.is_empty())
            {
                let mut results = vec![];
                for (agent, outcome, journal) in ready {
                    let messages = if let Some(journal) = journal {
                        journal.read_messages(&outcome.answer_message_ids).await?
                    } else {
                        vec![]
                    };
                    results.push(AgentResult {
                        agent_id: agent,
                        outcome,
                        messages,
                    });
                }
                return Ok(WaitResult {
                    reason: if available {
                        "input_available"
                    } else if closed {
                        "closed"
                    } else {
                        "run_finished"
                    }
                    .into(),
                    results,
                    agents,
                });
            }
            if tokio::time::Instant::now() >= deadline {
                return Ok(WaitResult {
                    reason: "timeout".into(),
                    results: vec![],
                    agents,
                });
            }
            tokio::select! {_=changed=>{},_=input=>{},_=tokio::time::sleep_until(deadline)=>{},_=caller.cancellation.cancelled()=>return Err(RuntimeError::cancelled())}
        }
    }
    async fn close(&self, caller: &WorkContext, id: &str) -> Result<CloseReceipt> {
        self.validate_caller(caller)?;
        caller.admit()?;
        {
            let s = self.state.lock().unwrap();
            if !Self::descendant(&s, &caller.agent_id, id) {
                return Err(RuntimeError::new(
                    "forbidden",
                    "close may only target descendants",
                ));
            }
        }
        self.request_close_children(id, true);
        Ok(CloseReceipt {
            agent_id: id.into(),
            lifecycle: self.state.lock().unwrap().nodes[id].lifecycle,
        })
    }
}
