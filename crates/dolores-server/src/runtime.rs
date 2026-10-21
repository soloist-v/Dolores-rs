//! Runtime ownership belongs to the embedding application, never a client connection.
use crate::{api, application::CoreService, events::EventHub};
use anyhow::Result;
use std::{path::PathBuf, sync::Arc};
use tokio::{sync::Mutex, task::JoinHandle};

pub struct Application {
    pub events: EventHub,
    inner: Mutex<Inner>,
    /// None uses Sidecar's persisted data-home preference.
    data_home: Option<PathBuf>,
    bridge: JoinHandle<()>,
}
#[derive(Default)]
struct Inner {
    core: Option<Arc<CoreService>>,
    root: Option<PathBuf>,
    stopped: bool,
}
impl Application {
    pub async fn new(data_home: Option<PathBuf>) -> Result<Arc<Self>> {
        let events = EventHub::default();
        // Subscribe before initialization, including background tool catalog work.
        let mut rx = dolores_infra::events::notify::subscribe_service_notify();
        let hub = events.clone();
        let bridge = tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(event) => api::emit_service_notification(&hub, event),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => hub.resync(),
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        let app = Arc::new(Self {
            events,
            inner: Mutex::new(Inner::default()),
            data_home,
            bridge,
        });
        if let Err(error) = app.core().await {
            let _ = app.shutdown().await;
            return Err(error);
        }
        Ok(app)
    }
    pub async fn current_core(&self) -> Option<Arc<CoreService>> {
        self.inner.lock().await.core.clone()
    }
    pub async fn core(&self) -> Result<Arc<CoreService>> {
        let mut inner = self.inner.lock().await;
        anyhow::ensure!(!inner.stopped, "Server is shutting down");
        let root = match &self.data_home {
            Some(root) => root.clone(),
            None => api::data_home_from_settings(&api::load_desktop_settings().await?)?,
        };
        if inner.root.as_ref() == Some(&root) {
            if let Some(core) = &inner.core {
                return Ok(core.clone());
            }
        }
        if let Some(core) = inner.core.as_ref() {
            core.shutdown().await?;
            self.events.reset();
        }
        inner.core = None;
        let core = Arc::new(CoreService::new(root.clone()).await?);
        inner.root = Some(root);
        inner.core = Some(core.clone());
        Ok(core)
    }
    pub async fn shutdown(&self) -> Result<()> {
        self.shutdown_until(tokio::time::Instant::now() + std::time::Duration::from_secs(5))
            .await
    }
    pub async fn shutdown_until(&self, deadline: tokio::time::Instant) -> Result<()> {
        let mut inner = self.inner.lock().await;
        inner.stopped = true;
        if let Some(core) = inner.core.as_ref() {
            core.shutdown_until(deadline).await?;
        }
        inner.core = None;
        self.bridge.abort();
        Ok(())
    }
}
impl Drop for Application {
    fn drop(&mut self) {
        self.bridge.abort();
    }
}
