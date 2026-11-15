//! Isolated, visible WebView pages supplied to the generic browser tool.
mod page;
mod screenshot;
mod scripts;
mod window;

use dolores_browser::{BrowserError, Operation};
use dolores_server::{BrowserHost, BrowserRequest, BrowserSession};
use page::Page;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{
    AppHandle,
    menu::{CheckMenuItem, Menu, MenuItem, Submenu},
};
use tokio::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use window::{BrowserWindow, platform_error};

const PREFIX: &str = "browser-";
const MAX_PAGES: usize = 8;
pub fn is_browser_window(label: &str) -> bool {
    label.starts_with(PREFIX)
}

pub(crate) fn restrict_commands(
    handler: impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static,
) -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static {
    move |invoke| {
        // A page navigating to a local origin still has an unprivileged window
        // identity. Application commands never become available to that page.
        if is_browser_window(invoke.message.webview().label()) {
            invoke
                .resolver
                .reject("Application commands are unavailable in browser windows");
            true
        } else {
            handler(invoke)
        }
    }
}

pub struct WebviewBrowserHost {
    app: AppHandle,
}
impl WebviewBrowserHost {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}
#[async_trait::async_trait]
impl BrowserHost for WebviewBrowserHost {
    async fn open(
        &self,
        profile: PathBuf,
        cancellation: CancellationToken,
        changed: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Arc<dyn BrowserSession>, BrowserError> {
        if cancellation.is_cancelled() {
            return Err(cancelled());
        }
        tokio::fs::create_dir_all(&profile)
            .await
            .map_err(|error| BrowserError::new("profile_error", error.to_string()))?;
        Ok(Arc::new_cyclic(|weak| Session {
            app: self.app.clone(),
            profile,
            lifetime: cancellation,
            pages: Mutex::new(BTreeMap::new()),
            browser: Mutex::new(None),
            serial: tokio::sync::Mutex::new(()),
            controls: tokio::sync::Mutex::new(()),
            closing: AtomicBool::new(false),
            self_weak: weak.clone(),
            changed,
        }))
    }
}
struct Session {
    app: AppHandle,
    profile: PathBuf,
    lifetime: CancellationToken,
    pages: Mutex<BTreeMap<String, Arc<Page>>>,
    browser: Mutex<Option<Arc<BrowserWindow>>>,
    serial: tokio::sync::Mutex<()>,
    controls: tokio::sync::Mutex<()>,
    closing: AtomicBool,
    self_weak: Weak<Session>,
    changed: Arc<dyn Fn() + Send + Sync>,
}
impl Session {
    fn target_page(&self, requested: Option<&str>) -> Result<Arc<Page>, BrowserError> {
        let id = requested
            .map(str::to_owned)
            .or_else(|| {
                self.current_browser()
                    .and_then(|b| b.active.lock().unwrap().clone())
            })
            .ok_or_else(|| {
                BrowserError::new(
                    "no_active_tab",
                    "No active tab; create one with new_tab or select one with activate_tab",
                )
            })?;
        self.pages
            .lock()
            .unwrap()
            .get(&id)
            .filter(|p| !p.is_closed())
            .cloned()
            .ok_or_else(|| {
                if requested.is_some() {
                    BrowserError::new(
                        "tab_not_found",
                        "No live page with this tabId belongs to this root session",
                    )
                } else {
                    BrowserError::new(
                        "no_active_tab",
                        "The active tab is closed; select an existing tab or create a new one",
                    )
                }
            })
    }
    fn current_browser(&self) -> Option<Arc<BrowserWindow>> {
        self.browser.lock().unwrap().clone()
    }
    fn latest_page(&self) -> Option<Arc<Page>> {
        let active = self
            .current_browser()
            .and_then(|browser| browser.active.lock().unwrap().clone());
        let pages = self.pages.lock().unwrap();
        active
            .and_then(|id| pages.get(&id).filter(|page| !page.is_closed()).cloned())
            .or_else(|| pages.values().rev().find(|page| !page.is_closed()).cloned())
    }
    async fn ensure_window(&self) -> Result<Arc<BrowserWindow>, BrowserError> {
        if self.closing.load(Ordering::Acquire) || self.lifetime.is_cancelled() {
            return Err(cancelled());
        }
        if let Some(browser) = self
            .current_browser()
            .filter(|browser| browser.is_open() && !browser.cancellation.is_cancelled())
        {
            return Ok(browser);
        }
        let browser = BrowserWindow::new(self.app.clone(), self.changed.clone());
        *self.browser.lock().unwrap() = Some(browser.clone());
        browser.build(self.self_weak.clone()).await?;
        Ok(browser)
    }
    fn refresh_menu(&self) -> Result<(), BrowserError> {
        let Some(browser) = self
            .current_browser()
            .filter(|browser| browser.is_open() && !browser.cancellation.is_cancelled())
        else {
            return Ok(());
        };
        let active = browser.active.lock().unwrap().clone();
        let pages = self
            .pages
            .lock()
            .unwrap()
            .values()
            .filter(|page| !page.is_closed())
            .cloned()
            .collect::<Vec<_>>();
        let menu = Menu::new(&self.app).map_err(platform_error)?;
        let tabs = Submenu::new(&self.app, "Tabs", true).map_err(platform_error)?;
        for page in pages.iter() {
            let item = CheckMenuItem::with_id(
                &self.app,
                format!("page-{}", page.id),
                page.title().replace('&', "&&"),
                true,
                active.as_deref() == Some(&page.id),
                None::<&str>,
            )
            .map_err(platform_error)?;
            tabs.append(&item).map_err(platform_error)?;
        }
        if pages.is_empty() {
            tabs.append(
                &MenuItem::new(&self.app, "No pages", false, None::<&str>)
                    .map_err(platform_error)?,
            )
            .map_err(platform_error)?;
        }
        menu.append(&tabs).map_err(platform_error)?;
        browser.native()?.set_menu(menu).map_err(platform_error)?;
        Ok(())
    }
    async fn open_page(
        &self,
        url: String,
        active: bool,
        deadline: Instant,
        cancellation: &CancellationToken,
    ) -> Result<Value, BrowserError> {
        {
            let mut pages = self.pages.lock().unwrap();
            pages.retain(|_, page| !page.is_closed());
            if pages.len() >= MAX_PAGES {
                return Err(BrowserError::new(
                    "tab_capacity",
                    "Close a page before opening another",
                ));
            }
        }
        let browser = self.ensure_window().await?;
        let blank = url == "about:blank";
        let page = Page::open(
            browser.clone(),
            self.profile.clone(),
            url,
            self.self_weak.clone(),
        )
        .await?;
        self.pages
            .lock()
            .unwrap()
            .insert(page.id.clone(), page.clone());
        (self.changed)();
        if self.lifetime.is_cancelled()
            || cancellation.is_cancelled()
            || browser.cancellation.is_cancelled()
        {
            page.close().await?;
            self.pages.lock().unwrap().remove(&page.id);
            return Err(cancelled());
        }
        if active || browser.active.lock().unwrap().is_none() {
            page.activate().await?;
        }
        self.refresh_menu()?;
        page.ready(deadline, None, !blank).await
    }
}
#[async_trait::async_trait]
impl BrowserSession for Session {
    fn is_open(&self) -> bool {
        self.current_browser()
            .is_some_and(|browser| browser.is_open())
    }
    fn page_count(&self) -> usize {
        self.pages
            .lock()
            .unwrap()
            .values()
            .filter(|page| !page.is_closed())
            .count()
    }
    async fn show(&self) -> Result<(), BrowserError> {
        let _controls = self.controls.lock().await;
        if self.lifetime.is_cancelled() {
            return Err(cancelled());
        }
        // Showing a background page remains responsive while a model waits on it.
        if let Some(page) = self.latest_page() {
            if page.activate().await.is_ok() {
                return self.current_browser().ok_or_else(cancelled)?.show();
            }
        }
        let _serial = tokio::select! {
            _ = self.lifetime.cancelled() => return Err(cancelled()),
            lock = self.serial.lock() => lock,
        };
        if self.lifetime.is_cancelled() {
            return Err(cancelled());
        }
        if let Some(page) = self.latest_page() {
            page.activate().await?;
        } else {
            self.open_page(
                "about:blank".into(),
                true,
                Instant::now() + Duration::from_secs(30),
                &self.lifetime,
            )
            .await?;
        }
        self.current_browser().ok_or_else(cancelled)?.show()
    }
    async fn close_window(&self) -> Result<(), BrowserError> {
        let _controls = self.controls.lock().await;
        self.closing.store(true, Ordering::Release);
        let browser = self.current_browser();
        // Interrupt page work before waiting for serialization, including Promise
        // evaluation. Its unconfirmed effects still settle as outcome_unknown.
        if let Some(browser) = &browser {
            browser.cancellation.cancel();
        }
        let _serial = self.serial.lock().await;
        let result = if let Some(browser) = browser {
            browser.destroy().await
        } else {
            Ok(())
        };
        if result.is_ok() {
            self.pages.lock().unwrap().clear();
            self.browser.lock().unwrap().take();
        }
        self.closing.store(false, Ordering::Release);
        (self.changed)();
        result
    }
    async fn execute(
        &self,
        request: BrowserRequest,
        cancellation: CancellationToken,
    ) -> Result<Value, BrowserError> {
        request.validate()?;
        let _serial = tokio::select! {
            _ = self.lifetime.cancelled() => return Err(cancelled()),
            _ = cancellation.cancelled() => return Err(cancelled()),
            lock = self.serial.lock() => lock,
        };
        if self.lifetime.is_cancelled()
            || cancellation.is_cancelled()
            || self.closing.load(Ordering::Acquire)
        {
            return Err(cancelled());
        }
        let deadline = Instant::now() + Duration::from_millis(request.effective_timeout_ms());
        match request.operation {
            Operation::Tabs {} => {
                let pages = {
                    let mut pages = self.pages.lock().unwrap();
                    pages.retain(|_, page| !page.is_closed());
                    pages.values().cloned().collect::<Vec<_>>()
                };
                let mut tabs = vec![];
                for page in pages {
                    if !page.is_closed() {
                        match page.info(deadline).await {
                            Ok(info) => tabs.push(info),
                            // Closing a native window can race its evaluation
                            // callback. Closed pages simply leave this listing.
                            Err(_) if page.is_closed() => {}
                            Err(error) => return Err(error),
                        }
                    }
                }
                // Use one selection snapshot for the listing, even if the
                // user switched tabs while page metadata was being read.
                let active = self
                    .current_browser()
                    .and_then(|b| b.active.lock().unwrap().clone());
                for tab in &mut tabs {
                    tab["active"] = json!(tab["tabId"].as_str() == active.as_deref());
                }
                Ok(
                    json!({"tabs":tabs,"activeTabId":active,"engine":"webview","inputMode":"dom","maxTabs":MAX_PAGES,"singleWindow":true}),
                )
            }
            Operation::NewTab { url, active } => {
                self.open_page(url, active, deadline, &cancellation).await
            }
            operation => {
                // Resolve once, after entering the dispatch gate. A user tab
                // switch during an awaited operation cannot retarget its work.
                let page = self.target_page(request.tab_id.as_deref())?;
                let id = page.id.as_str();
                let evaluate = matches!(operation, Operation::Evaluate { .. });
                let mut result = match operation {
                    Operation::CloseTab {} => {
                        let was_active = self
                            .current_browser()
                            .is_some_and(|b| b.active.lock().unwrap().as_deref() == Some(id));
                        page.close().await?;
                        self.pages.lock().unwrap().remove(id);
                        if was_active && let Some(next) = self.latest_page() {
                            next.activate().await?;
                        }
                        self.refresh_menu()?;
                        Ok(json!({"tabId":id,"closed":true}))
                    }
                    Operation::ActivateTab {} => page.activate().await,
                    Operation::Screenshot { .. } => page.screenshot(deadline, cancellation).await,
                    Operation::Navigate { .. }
                    | Operation::Back {}
                    | Operation::Forward {}
                    | Operation::Reload {} => page.navigate(operation, deadline).await,
                    operation => page.dom(operation, deadline, cancellation).await,
                };
                if result
                    .as_ref()
                    .is_err_and(|error| error.code == "outcome_unknown")
                {
                    // A missing callback/job is not evidence that page work
                    // stopped. Join native teardown before releasing this
                    // session's serial gate and the invocation's resource lease.
                    page.close().await?;
                }
                if !evaluate && let Ok(Value::Object(value)) = &mut result {
                    value.insert("tabId".into(), json!(id));
                }
                result
            }
        }
    }
    async fn close(&self, _deadline: Instant) -> Result<(), BrowserError> {
        self.lifetime.cancel();
        self.close_window().await
    }
}
fn cancelled() -> BrowserError {
    BrowserError::new("cancelled", "Browser action was cancelled before dispatch")
}
