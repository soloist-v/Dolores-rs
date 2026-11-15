//! A weak product index into the same supervised resources used by agent tools.
//! Looking at state never starts a browser, and the index owns no browser lifetime.
use super::*;
use std::collections::HashMap;

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserState {
    pub root_session_id: String,
    pub available: bool,
    pub open: bool,
    pub page_count: usize,
}

#[derive(Clone)]
pub struct BrowserRegistry {
    host: Option<Arc<dyn BrowserHost>>,
    roots: Arc<Mutex<HashMap<String, Weak<BrowserControl>>>>,
}
impl BrowserRegistry {
    pub fn new(host: Option<Arc<dyn BrowserHost>>) -> Self {
        Self {
            host,
            roots: Default::default(),
        }
    }
    pub fn available(&self) -> bool {
        self.host.is_some()
    }
    pub(crate) fn tool(&self, root: &str, profile: PathBuf) -> anyhow::Result<Tool> {
        let mut roots = self.roots.lock().unwrap();
        roots.retain(|_, control| {
            control
                .upgrade()
                .is_some_and(|control| control.resource.managed().snapshot().phase != "closed")
        });
        anyhow::ensure!(
            !roots.contains_key(root),
            "browser root {root} is already loaded or draining"
        );
        let id = root.to_owned();
        let changed = Arc::new(move || {
            crate::events::notify::service_notify(
                crate::events::notify::ServiceNotification::DataChanged(
                    crate::events::event::DataChangedEvent::Browser {
                        root_session_id: id.clone(),
                    },
                ),
            );
        });
        let (tool, control) = make_control(self.host.clone(), profile, changed);
        roots.insert(root.to_owned(), Arc::downgrade(&control));
        Ok(tool)
    }
    pub fn state(&self, root: &str) -> BrowserState {
        let control = self.roots.lock().unwrap().get(root).and_then(Weak::upgrade);
        let page_count = control.as_ref().map_or(0, |control| control.page_count());
        BrowserState {
            root_session_id: root.to_owned(),
            available: self.available(),
            open: control.is_some_and(|control| control.is_open()),
            page_count,
        }
    }
    pub async fn show(&self, root: &str) -> anyhow::Result<BrowserState> {
        anyhow::ensure!(
            self.available(),
            "The embedding host does not provide a WebView browser"
        );
        let control = self
            .roots
            .lock()
            .unwrap()
            .get(root)
            .and_then(Weak::upgrade)
            .ok_or_else(|| anyhow::anyhow!("The root session's browser resource is not loaded"))?;
        let task = tokio::spawn(async move { control.show().await });
        task.await??;
        Ok(self.state(root))
    }
    pub async fn close_window(&self, root: &str) -> anyhow::Result<BrowserState> {
        let control = self.roots.lock().unwrap().get(root).and_then(Weak::upgrade);
        if let Some(control) = control.filter(|control| control.is_open()) {
            tokio::spawn(async move { control.close_window().await }).await??;
        }
        Ok(self.state(root))
    }
}
