//! One native, initially hidden window per root browser. Pages are child WebViews.
use super::{PREFIX, Session, cancelled};
use dolores_browser::BrowserError;
use std::sync::{Arc, Mutex, Weak};
use tauri::{AppHandle, Manager, Webview, Window, WindowEvent, window::WindowBuilder};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

const INITIAL_WIDTH: f64 = 1100.0;
const INITIAL_HEIGHT: f64 = 800.0;

pub struct BrowserWindow {
    pub app: AppHandle,
    pub label: String,
    /// Cancels page work before joining native destruction.
    pub cancellation: CancellationToken,
    destroyed: CancellationToken,
    pub active: Mutex<Option<String>>,
    selection: Mutex<()>,
    pub changed: Arc<dyn Fn() + Send + Sync>,
}
impl BrowserWindow {
    pub fn new(app: AppHandle, changed: Arc<dyn Fn() + Send + Sync>) -> Arc<Self> {
        Arc::new(Self {
            app,
            label: format!("{PREFIX}{}", uuid::Uuid::now_v7()),
            cancellation: CancellationToken::new(),
            destroyed: CancellationToken::new(),
            active: Mutex::new(None),
            selection: Mutex::new(()),
            changed,
        })
    }
    pub async fn build(self: &Arc<Self>, session: Weak<Session>) -> Result<(), BrowserError> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            let menu_session = session.clone();
            let window = WindowBuilder::new(&this.app, &this.label)
                .title("Dolores Browser")
                .inner_size(INITIAL_WIDTH, INITIAL_HEIGHT)
                .min_inner_size(480.0, 320.0)
                .transparent(false)
                .decorations(true)
                .visible(false)
                .focused(false)
                .skip_taskbar(true)
                .on_menu_event(move |_, event| {
                    if let (Some(session), Some(id)) = (
                        menu_session.upgrade(),
                        event.id().as_ref().strip_prefix("page-"),
                    ) {
                        let page = session.pages.lock().unwrap().get(id).cloned();
                        if let Some(page) = page {
                            tauri::async_runtime::spawn(async move {
                                let _ = page.activate().await;
                            });
                        }
                    }
                })
                .build()
                .map_err(platform_error)?;
            let events = this.clone();
            let hide = window.clone();
            window.on_window_event(move |event| match event {
                WindowEvent::CloseRequested { api, .. } => {
                    api.prevent_close();
                    let _ = hide.hide();
                    (events.changed)();
                }
                WindowEvent::Destroyed => {
                    events.cancellation.cancel();
                    events.destroyed.cancel();
                    (events.changed)();
                }
                _ => {}
            });
            Ok::<_, BrowserError>(())
        })
        .await
        .map_err(platform_error)??;
        if self.cancellation.is_cancelled() {
            self.destroy().await?;
            return Err(cancelled());
        }
        (self.changed)();
        Ok(())
    }
    pub fn native(&self) -> Result<Window, BrowserError> {
        self.app
            .get_window(&self.label)
            .ok_or_else(|| BrowserError::new("browser_closed", "The browser window is closed"))
    }
    pub fn is_open(&self) -> bool {
        !self.destroyed.is_cancelled() && self.app.get_window(&self.label).is_some()
    }
    pub fn viewport_size(&self) -> Result<tauri::PhysicalSize<u32>, BrowserError> {
        let window = self.native()?;
        let size = window.inner_size().map_err(platform_error)?;
        // An unmapped GTK window has not necessarily received its first size
        // allocation. Give background pages the configured initial viewport.
        if size.width > 1 && size.height > 1 {
            return Ok(size);
        }
        Ok(tauri::LogicalSize::new(INITIAL_WIDTH, INITIAL_HEIGHT)
            .to_physical(window.scale_factor().map_err(platform_error)?))
    }
    pub fn select(&self, view: &Webview, id: &str) -> Result<(), BrowserError> {
        let _selection = self.selection.lock().unwrap();
        if self.cancellation.is_cancelled() {
            return Err(cancelled());
        }
        // A tab switch changes child visibility, never the root window visibility.
        for other in self.native()?.webviews() {
            if other.label() != view.label() {
                other.hide().map_err(platform_error)?;
            }
        }
        view.show().map_err(platform_error)?;
        *self.active.lock().unwrap() = Some(id.to_owned());
        Ok(())
    }
    pub fn show(&self) -> Result<(), BrowserError> {
        if self.cancellation.is_cancelled() {
            return Err(cancelled());
        }
        let window = self.native()?;
        window.unminimize().map_err(platform_error)?;
        window.show().map_err(platform_error)?;
        window.set_focus().map_err(platform_error)?;
        // GTK shows child widgets when the top-level window becomes visible.
        // Reapply tab visibility after that queued show, preserving the selected
        // page and keeping inactive pages hidden.
        let active = self.active.lock().unwrap().clone();
        if let Some(id) = active {
            if let Some(view) = self.app.get_webview(&format!("browser-page-{id}")) {
                self.select(&view, &id)?;
            }
        }
        (self.changed)();
        Ok(())
    }
    pub async fn destroy(&self) -> Result<(), BrowserError> {
        self.cancellation.cancel();
        if let Some(window) = self.app.get_window(&self.label) {
            if let Err(error) = window.destroy() {
                if self.app.get_window(&self.label).is_some() {
                    return Err(platform_error(error));
                }
            }
            self.destroyed.cancelled().await;
        }
        Ok(())
    }
    /// Queue a barrier after closing a child view, so local native teardown is
    /// acknowledged before an effectful operation reports outcome_unknown.
    pub async fn settle(&self) -> Result<(), BrowserError> {
        if let Ok(window) = self.native() {
            let (tx, rx) = oneshot::channel();
            window
                .run_on_main_thread(move || {
                    let _ = tx.send(());
                })
                .map_err(platform_error)?;
            rx.await.map_err(platform_error)?;
        }
        Ok(())
    }
}
pub(super) fn platform_error(error: impl std::fmt::Display) -> BrowserError {
    BrowserError::new("webview_error", error.to_string())
}
