//! Sidecar owns the embedded server from startup to process exit.
use dolores_server::{Server, ServerInfo, ServerOptions, WebAsset};
use tauri::State;
use tokio::sync::Mutex;

include!(concat!(env!("OUT_DIR"), "/web_assets.rs"));
#[derive(Default)]
pub struct SidecarServerState {
    server: Mutex<Option<Server>>,
}
impl SidecarServerState {
    pub async fn start(&self) -> Result<ServerInfo, String> {
        let mut server = self.server.lock().await;
        if let Some(server) = server.as_ref() {
            return Ok(server.info.clone());
        }
        let running = Server::start(ServerOptions {
            assets: WEB_ASSETS,
            ..ServerOptions::default()
        })
        .await
        .map_err(|error| format!("{error:#}"))?;
        let info = running.info.clone();
        *server = Some(running);
        Ok(info)
    }
    pub async fn shutdown(&self) {
        if let Some(mut server) = self.server.lock().await.take() {
            if let Err(error) = server.shutdown().await {
                eprintln!("Incomplete Sidecar server shutdown: {error:#}");
            }
        }
    }
}
#[tauri::command]
pub async fn server_connection_info(
    state: State<'_, SidecarServerState>,
) -> Result<ServerInfo, String> {
    state.start().await
}
