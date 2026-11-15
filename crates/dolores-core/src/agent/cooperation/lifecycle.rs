use super::*;
impl TaskScope {
    pub(crate) fn actor_exited(&self, agent: &str) {
        if agent != self.root {
            self.launch_close(agent);
        }
        self.notify();
    }
    pub(crate) fn on_intent(&self, run: &str) {
        let stopping = self
            .state
            .lock()
            .unwrap()
            .runs
            .get(run)
            .and_then(|r| r.handle.upgrade())
            .and_then(|r| r.control.gate.lock().unwrap().intent.clone())
            .is_some_and(|i| !matches!(i, EndIntent::Completed));
        if !stopping {
            self.notify();
            return;
        }
        if run == self.id {
            self.begin_sealing("root stopping");
        } else {
            self.supersede_descendants(run);
        }
    }
    pub(crate) fn supersede_descendants(&self, run: &str) {
        let owner = self
            .state
            .lock()
            .unwrap()
            .runs
            .get(run)
            .map(|r| r.agent.clone());
        if let Some(owner) = owner {
            self.request_close_children(&owner, false);
        }
    }
    pub(crate) fn request_close_children(&self, parent: &str, include_self: bool) {
        let ids = {
            let s = self.state.lock().unwrap();
            s.nodes
                .keys()
                .filter(|id| (include_self && *id == parent) || Self::descendant(&s, parent, id))
                .cloned()
                .collect::<Vec<_>>()
        };
        for id in ids {
            self.launch_close(&id);
        }
        self.notify();
    }
    pub(crate) fn launch_close(&self, id: &str) {
        let start = {
            let mut s = self.state.lock().unwrap();
            let Some(n) = s.nodes.get_mut(id) else {
                return;
            };
            if n.lifecycle == AgentLifecycle::Closed || n.close_started {
                false
            } else {
                n.lifecycle = AgentLifecycle::Closing;
                n.close_started = true;
                s.revision += 1;
                true
            }
        };
        if !start {
            return;
        }
        let scope = self.arc();
        let id = id.to_owned();
        tokio::spawn(async move {
            scope
                .record(
                    &format!("agent:{id}:closing"),
                    ControlEvent::AgentClosing {
                        agent_id: id.clone(),
                    },
                )
                .await;
            loop {
                let notified = scope.changed.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                let (life, handle, factory, registered) = {
                    let s = scope.state.lock().unwrap();
                    let n = &s.nodes[&id];
                    (
                        n.lifecycle,
                        n.handle.as_ref().and_then(WeakAgentHandle::upgrade),
                        n.factory.clone(),
                        n.handle.is_some(),
                    )
                };
                if life == AgentLifecycle::Closed {
                    break;
                }
                if let Some(handle) = &handle {
                    let report = handle
                        .shutdown_until(
                            tokio::time::Instant::now() + std::time::Duration::from_secs(5),
                        )
                        .await;
                    if !report.complete {
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                        continue;
                    }
                }
                // An expired registered handle proves the runtime supervisor has
                // exited. An unassigned handle still belongs to an opening job.
                if handle.is_some() || registered {
                    if let Some(factory) = factory {
                        if factory.closed(&id).await.is_err() {
                            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                            continue;
                        }
                    }
                    scope
                        .record(
                            &format!("agent:{id}:closed"),
                            ControlEvent::AgentClosed {
                                agent_id: id.clone(),
                            },
                        )
                        .await;
                    {
                        let mut s = scope.state.lock().unwrap();
                        s.nodes.get_mut(&id).unwrap().lifecycle = AgentLifecycle::Closed;
                        s.revision += 1;
                    }
                    scope.notify();
                    break;
                }
                notified.await;
            }
        });
    }
    pub(crate) fn begin_sealing(&self, reason: &str) {
        let start = {
            let mut s = self.state.lock().unwrap();
            if s.phase == Phase::Closed || s.draining {
                false
            } else {
                s.phase = Phase::Sealing;
                s.draining = true;
                s.revision += 1;
                true
            }
        };
        if !start {
            return;
        }
        let scope = self.arc();
        let reason = reason.to_owned();
        tokio::spawn(async move {
            scope
                .record("sealing", ControlEvent::ScopeSealing { reason })
                .await;
            scope.request_close_children(&scope.root, false);
            loop {
                let notified = scope.changed.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                let ready = {
                    let s = scope.state.lock().unwrap();
                    s.intake == 0
                        && s.operations == 0
                        && s.nodes.iter().all(|(id, n)| {
                            id == &scope.root || n.lifecycle == AgentLifecycle::Closed
                        })
                        && s.runs.values().all(|r| {
                            r.bound
                                && (r.agent == scope.root
                                    || (!r.notice_pending
                                        && r.handle.upgrade().is_none_or(|r| {
                                            matches!(r.snapshot().state, RunState::Finished { .. })
                                        })))
                        })
                };
                if ready {
                    scope.record("closed", ControlEvent::ScopeClosed).await;
                    {
                        let mut s = scope.state.lock().unwrap();
                        s.phase = Phase::Closed;
                        s.revision += 1;
                    }
                    scope.notify();
                    break;
                }
                notified.await;
            }
        });
        self.notify();
    }
    pub(crate) async fn completion_ready(&self, root: &RunHandle) -> bool {
        loop {
            let notified = self.changed.notified();
            let input = root.control.changed.notified();
            tokio::pin!(notified, input);
            notified.as_mut().enable();
            input.as_mut().enable();
            if root.has_pending_input() || root.control.gate.lock().unwrap().intent.is_some() {
                return false;
            }
            let quiescent = {
                let mut s = self.state.lock().unwrap();
                let ready = s.phase == Phase::Open
                    && s.intake == 0
                    && s.operations == 0
                    && s.runs.values().all(|r| {
                        r.agent == self.root
                            || (r.bound
                                && !r.notice_pending
                                && r.handle.upgrade().is_none_or(|r| {
                                    matches!(r.snapshot().state, RunState::Finished { .. })
                                }))
                    })
                    && s.nodes.values().all(|n| {
                        !matches!(
                            n.lifecycle,
                            AgentLifecycle::Opening | AgentLifecycle::Closing
                        ) && n
                            .handle
                            .as_ref()
                            .and_then(WeakAgentHandle::upgrade)
                            .and_then(|a| a.current_run())
                            .is_none_or(|r| !r.has_pending_input())
                    });
                if ready {
                    s.phase = Phase::Sealing;
                }
                ready
            };
            if quiescent {
                self.begin_sealing("normal completion");
                self.drain().await;
                return true;
            }
            {
                root.control.gate.lock().unwrap().stage = Stage::JoiningChildren;
            }
            root.control.publish();
            tokio::select! {_ = notified=>{},_ = input=>{}}
        }
    }
    pub(crate) async fn drain(&self) {
        if self.state.lock().unwrap().phase == Phase::Open {
            self.begin_sealing("root finalization");
        }
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.is_closed() {
                return;
            }
            changed.await;
        }
    }
}
