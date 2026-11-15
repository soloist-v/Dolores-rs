//! Typed resource values. Startup and cleanup outlive individual waiters.
use anyhow::{Result, anyhow};
use async_trait::async_trait;
use futures_util::FutureExt;
use serde::Serialize;
use std::{any::Any, ops::Deref, panic::AssertUnwindSafe, sync::Arc};
use tokio::sync::Notify;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

pub struct StartContext {
    pub cancellation: CancellationToken,
}
pub struct ShutdownContext {
    pub deadline: Instant,
}

#[async_trait]
pub trait ResourceSpec: Send + Sync + 'static {
    type State: Send + Sync + 'static;
    async fn start(&self, context: &StartContext) -> Result<Self::State>;
    async fn close(&self, state: Self::State, context: &ShutdownContext) -> Result<()>;
}

#[derive(Debug, Clone, Serialize)]
pub struct ResourceSnapshot {
    pub id: String,
    pub generation: u64,
    pub phase: String,
    pub leases: usize,
    pub error: Option<String>,
}

enum Phase<S> {
    Dormant,
    Starting,
    Ready(Arc<S>),
    Failed(String),
    Closing,
    Closed(Result<(), String>),
}
struct State<S> {
    phase: Phase<S>,
    leases: usize,
    accepting: bool,
    generation: u64,
    root: Option<dolores_core::agent::ToolDomainIdentity>,
}
struct ResourceCell<R: ResourceSpec> {
    id: String,
    spec: R,
    startup_cancel: parking_lot::Mutex<CancellationToken>,
    state: parking_lot::Mutex<State<R::State>>,
    changed: Notify,
    notifier: parking_lot::Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

pub struct ResourceHandle<R: ResourceSpec> {
    cell: Arc<ResourceCell<R>>,
}
impl<R: ResourceSpec> Clone for ResourceHandle<R> {
    fn clone(&self) -> Self {
        Self {
            cell: self.cell.clone(),
        }
    }
}

impl<R: ResourceSpec> ResourceHandle<R> {
    pub fn new(id: impl Into<String>, spec: R) -> Self {
        Self {
            cell: Arc::new(ResourceCell {
                id: id.into(),
                spec,
                startup_cancel: parking_lot::Mutex::new(CancellationToken::new()),
                state: parking_lot::Mutex::new(State {
                    phase: Phase::Dormant,
                    leases: 0,
                    accepting: true,
                    generation: 1,
                    root: None,
                }),
                notifier: parking_lot::Mutex::new(None),
                changed: Notify::new(),
            }),
        }
    }
    pub fn id(&self) -> &str {
        &self.cell.id
    }
    pub(crate) fn spec(&self) -> &R {
        &self.cell.spec
    }
    pub(crate) fn managed(&self) -> Arc<dyn ManagedResource> {
        self.cell.clone()
    }
    pub(crate) async fn lease(&self) -> Result<ResourceLease<R::State>> {
        self.cell.clone().acquire().await
    }
}

/// The State is borrowed, never exported as a clonable raw Arc.
pub struct ResourceLease<S: Send + Sync + 'static> {
    value: Option<Arc<S>>,
    release: Option<Box<dyn FnOnce() + Send + Sync>>,
    pub generation: u64,
}
impl<S: Send + Sync> Deref for ResourceLease<S> {
    type Target = S;
    fn deref(&self) -> &S {
        self.value.as_deref().expect("live lease")
    }
}
impl<S: Send + Sync> Drop for ResourceLease<S> {
    fn drop(&mut self) {
        drop(self.value.take());
        if let Some(release) = self.release.take() {
            release();
        }
    }
}

pub(crate) struct ErasedLease {
    pub id: String,
    pub generation: u64,
    cell: Arc<dyn ManagedResource>,
    value: Box<dyn Any + Send + Sync>,
}
impl ErasedLease {
    pub fn get<R: ResourceSpec>(&self, handle: &ResourceHandle<R>) -> Option<&R::State> {
        (self.id == handle.id() && Arc::ptr_eq(&self.cell, &handle.managed()))
            .then(|| self.value.downcast_ref::<ResourceLease<R::State>>())
            .flatten()
            .map(Deref::deref)
    }
}

#[async_trait]
pub(crate) trait ManagedResource: Send + Sync {
    fn id(&self) -> &str;
    fn snapshot(&self) -> ResourceSnapshot;
    fn bind_lifetime(
        &self,
        identity: &dolores_core::agent::ToolDomainIdentity,
        parent: &CancellationToken,
    ) -> Result<()>;
    fn stop_admission(&self);
    fn set_notifier(&self, notifier: Arc<dyn Fn() + Send + Sync>);
    async fn acquire_erased(self: Arc<Self>) -> Result<ErasedLease>;
    async fn close(self: Arc<Self>, deadline: Instant) -> Result<()>;
}

impl<R: ResourceSpec> ResourceCell<R> {
    fn notify(&self) {
        self.changed.notify_waiters();
        if let Some(notifier) = self.notifier.lock().as_ref() {
            notifier();
        }
    }
    async fn acquire(self: Arc<Self>) -> Result<ResourceLease<R::State>> {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            {
                let mut state = self.state.lock();
                if !state.accepting || self.startup_cancel.lock().is_cancelled() {
                    return Err(super::RuntimeError::Draining.into());
                }
                match &state.phase {
                    Phase::Ready(value) => {
                        let value = value.clone();
                        let generation = state.generation;
                        state.leases += 1;
                        let cell = self.clone();
                        return Ok(ResourceLease {
                            value: Some(value),
                            generation,
                            release: Some(Box::new(move || {
                                cell.state.lock().leases -= 1;
                                cell.notify();
                            })),
                        });
                    }
                    Phase::Failed(error) => {
                        return Err(
                            super::RuntimeError::Startup(format!("{}: {error}", self.id)).into(),
                        );
                    }
                    Phase::Dormant => {
                        state.phase = Phase::Starting;
                        let cell = self.clone();
                        // Install Starting before spawning: all waiters share this task.
                        tokio::spawn(async move {
                            let context = StartContext {
                                cancellation: cell.startup_cancel.lock().clone(),
                            };
                            let result = AssertUnwindSafe(cell.spec.start(&context))
                                .catch_unwind()
                                .await;
                            cell.state.lock().phase = match result {
                                Ok(Ok(value)) => Phase::Ready(Arc::new(value)),
                                Ok(Err(error)) => Phase::Failed(format!("{error:#}")),
                                Err(_) => Phase::Failed("resource startup panicked".into()),
                            };
                            cell.notify();
                        });
                    }
                    Phase::Starting => {}
                    Phase::Closing | Phase::Closed(_) => {
                        return Err(anyhow!("resource {} is closed", self.id));
                    }
                }
            }
            changed.await;
        }
    }
}

#[async_trait]
impl<R: ResourceSpec> ManagedResource for ResourceCell<R> {
    fn id(&self) -> &str {
        &self.id
    }
    fn set_notifier(&self, notifier: Arc<dyn Fn() + Send + Sync>) {
        *self.notifier.lock() = Some(notifier);
    }
    fn snapshot(&self) -> ResourceSnapshot {
        let state = self.state.lock();
        let (phase, error) = match &state.phase {
            Phase::Dormant => ("dormant", None),
            Phase::Starting => ("starting", None),
            Phase::Ready(_) => ("ready", None),
            Phase::Failed(error) => ("failed", Some(error.clone())),
            Phase::Closing => ("closing", None),
            Phase::Closed(result) => ("closed", result.clone().err()),
        };
        ResourceSnapshot {
            id: self.id.clone(),
            generation: state.generation,
            phase: phase.into(),
            leases: state.leases,
            error,
        }
    }
    fn bind_lifetime(
        &self,
        identity: &dolores_core::agent::ToolDomainIdentity,
        parent: &CancellationToken,
    ) -> Result<()> {
        let mut state = self.state.lock();
        if let Some(root) = &state.root {
            anyhow::ensure!(
                root.same_domain(identity),
                "resource {} already belongs to another root",
                self.id
            );
            return Ok(());
        }
        anyhow::ensure!(
            matches!(state.phase, Phase::Dormant),
            "resource must enter root supervision before startup"
        );
        anyhow::ensure!(!parent.is_cancelled(), "root admission is closed");
        state.root = Some(identity.clone());
        *self.startup_cancel.lock() = parent.child_token();
        Ok(())
    }
    fn stop_admission(&self) {
        self.state.lock().accepting = false;
        self.startup_cancel.lock().cancel();
        self.notify();
    }
    async fn acquire_erased(self: Arc<Self>) -> Result<ErasedLease> {
        let id = self.id.clone();
        let cell = self.clone();
        let lease = self.acquire().await?;
        Ok(ErasedLease {
            id,
            cell,
            generation: lease.generation,
            value: Box::new(lease),
        })
    }
    async fn close(self: Arc<Self>, deadline: Instant) -> Result<()> {
        self.stop_admission();
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let ready = {
                let mut state = self.state.lock();
                match &state.phase {
                    Phase::Closed(result) => return result.clone().map_err(|error| anyhow!(error)),
                    Phase::Dormant | Phase::Failed(_) if state.leases == 0 => {
                        state.phase = Phase::Closed(Ok(()));
                        self.notify();
                        return Ok(());
                    }
                    Phase::Ready(_) if state.leases == 0 => {
                        let Phase::Ready(value) =
                            std::mem::replace(&mut state.phase, Phase::Closing)
                        else {
                            unreachable!()
                        };
                        Some(value)
                    }
                    _ => None,
                }
            };
            if let Some(value) = ready {
                let cell = self.clone();
                // Cleanup too has a single owner and survives cancellation of close waiters.
                tokio::spawn(async move {
                    let result = match Arc::try_unwrap(value) {
                        Ok(value) => match AssertUnwindSafe(
                            cell.spec.close(value, &ShutdownContext { deadline }),
                        )
                        .catch_unwind()
                        .await
                        {
                            Ok(result) => result.map_err(|error| format!("{error:#}")),
                            Err(_) => Err("resource cleanup panicked".into()),
                        },
                        Err(_) => Err("resource state escaped its registered leases".into()),
                    };
                    cell.state.lock().phase = Phase::Closed(result);
                    cell.notify();
                });
            }
            changed.await;
        }
    }
}
