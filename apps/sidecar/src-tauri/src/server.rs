//! Sidecar owns the embedded server from startup to process exit.
use dolores_server::{Server, ServerInfo, ServerOptions, WebAsset};
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{Manager, State};
use tokio::sync::Mutex;

include!(concat!(env!("OUT_DIR"), "/web_assets.rs"));
#[derive(Default)]
pub struct SidecarServerState {
    server: Mutex<Option<Server>>,
    stopping: AtomicBool,
    stopped: AtomicBool,
}
impl SidecarServerState {
    pub async fn start(&self, app: &tauri::AppHandle) -> Result<ServerInfo, String> {
        if self.stopping.load(Ordering::Acquire) {
            return Err("Dolores is shutting down".into());
        }
        let mut server = self.server.lock().await;
        if let Some(server) = server.as_ref() {
            return Ok(server.info.clone());
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        match tokio::task::spawn_blocking(crate::browser::prepare).await {
            Ok(Ok(())) => {}
            result => tracing::warn!(?result, "Failed to prepare the browser native bridge"),
        }
        let runtime_root = app.path().resource_dir().map_err(|error| error.to_string())?.join("runtimes");
        #[cfg(debug_assertions)]
        let runtime_root = if runtime_root.is_dir() {runtime_root} else {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target/bundled-runtimes")
                .join(env!("DOLORES_BUILD_TARGET")).join("runtimes")
        };
        let running = Server::start(ServerOptions {
            assets: WEB_ASSETS,
            runtime_root: Some(runtime_root),
            browser: Some(std::sync::Arc::new(
                crate::webview_browser::WebviewBrowserHost::new(app.clone()),
            )),
            ..ServerOptions::default()
        })
        .await
        .map_err(|error| format!("{error:#}"))?;
        let info = running.info.clone();
        *server = Some(running);
        Ok(info)
    }
    pub async fn core(
        &self,
    ) -> Result<std::sync::Arc<dolores_server::application::CoreService>, String> {
        if self.stopping.load(Ordering::Acquire) {
            return Err("Dolores is shutting down".into());
        }
        let application = self
            .server
            .lock()
            .await
            .as_ref()
            .ok_or("Dolores server is not running")?
            .application();
        application
            .core()
            .await
            .map_err(|error| format!("{error:#}"))
    }

    pub async fn shutdown(&self) {
        if let Some(mut server) = self.server.lock().await.take() {
            if let Err(error) = server.shutdown().await {
                eprintln!("Incomplete Sidecar server shutdown: {error:#}");
            }
        }
        self.stopped.store(true, Ordering::Release);
    }
    pub fn shutdown_complete(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }
    pub fn request_shutdown(&self, app: &tauri::AppHandle) {
        if self.stopping.swap(true, Ordering::AcqRel) {
            return;
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            app.state::<SidecarServerState>().shutdown().await;
            app.exit(0);
        });
    }
}
#[tauri::command]
pub async fn server_connection_info(
    app: tauri::AppHandle,
    state: State<'_, SidecarServerState>,
) -> Result<ServerInfo, String> {
    state.start(&app).await
}
