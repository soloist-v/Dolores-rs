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
    builtin_installers: &'static [crate::BuiltinInstaller],
    browser: Option<Arc<dyn crate::BrowserHost>>,
    runtime_root: Option<PathBuf>,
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
        Self::with_installers(data_home, &[]).await
    }
    pub async fn with_installers(
        data_home: Option<PathBuf>,
        builtin_installers: &'static [crate::BuiltinInstaller],
    ) -> Result<Arc<Self>> {
        Self::with_browser(data_home, builtin_installers, None).await
    }
    pub async fn with_browser(
        data_home: Option<PathBuf>,
        builtin_installers: &'static [crate::BuiltinInstaller],
        browser: Option<Arc<dyn crate::BrowserHost>>,
    ) -> Result<Arc<Self>> {
        Box::pin(Self::with_runtimes(data_home, builtin_installers, browser, None)).await
    }
    pub async fn with_runtimes(
        data_home: Option<PathBuf>,
        builtin_installers: &'static [crate::BuiltinInstaller],
        browser: Option<Arc<dyn crate::BrowserHost>>,
        runtime_root: Option<PathBuf>,
    ) -> Result<Arc<Self>> {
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
            builtin_installers,
            browser,
            runtime_root,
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

    /// Lifecycle invalidations query the live controller. A delayed outbox item
    /// cannot replace a newer run's state with an older cached projection.
    pub async fn event_state(
        &self,
        parameters: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let cached = self.events.read_state(parameters.clone())?;
        if parameters["topic"] == "sidecar://agent-run-state" {
            if let (Some(core), Some(key)) = (self.current_core().await, parameters["key"].as_str())
            {
                let session = key.strip_suffix(':').unwrap_or(key);
                if let Some(snapshot) = core.run_snapshot(session) {
                    return Ok(live_run_payload(session, snapshot, &cached));
                }
            }
        }
        Ok(cached)
    }

    pub async fn event_states(&self) -> serde_json::Value {
        let mut snapshots = self.events.read_states();
        if let (Some(core), Some(items)) = (self.current_core().await, snapshots.as_array_mut()) {
            for item in items {
                if item["topic"] != "sidecar://agent-run-state" {
                    continue;
                }
                let Some(session) = item["payload"]["sessionId"].as_str().map(str::to_owned) else {
                    continue;
                };
                if let Some(snapshot) = core.run_snapshot(&session) {
                    item["payload"] = live_run_payload(&session, snapshot, &item["payload"]);
                }
            }
        }
        snapshots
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
        let core = Arc::new(
            Box::pin(CoreService::with_runtimes(root.clone(), self.builtin_installers, self.browser.clone(), self.runtime_root.clone()))
                .await?,
        );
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

fn run_state_payload(
    session: &str,
    snapshot: dolores_core::agent::RunSnapshot,
) -> serde_json::Value {
    use dolores_core::agent::{EndIntent, RunState};
    let state = match snapshot.state {
        RunState::Queued | RunState::Active { .. } => "running",
        RunState::Draining {
            intent: EndIntent::Interrupted(_),
        } => "stopping",
        RunState::Draining { .. } => "finalizing",
        RunState::Finished { outcome } => outcome.resolution().status(),
    };
    serde_json::json!({"sessionId":session,"runId":snapshot.run_id,"state":state})
}

fn live_run_payload(
    session: &str,
    snapshot: dolores_core::agent::RunSnapshot,
    cached: &serde_json::Value,
) -> serde_json::Value {
    let current = run_state_payload(session, snapshot);
    let terminal = |state: &serde_json::Value| {
        state.as_str().is_some_and(|value| {
            matches!(value, "completed" | "interrupted" | "limited" | "failed")
        })
    };
    // A confirmed terminal commit can precede the controller's final watch update.
    if cached["runId"] == current["runId"]
        && terminal(&cached["state"])
        && !terminal(&current["state"])
    {
        cached.clone()
    } else {
        current
    }
}
