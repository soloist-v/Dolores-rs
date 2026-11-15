//! Desktop capabilities. Business operations are served by dolores-server over HTTP.
pub use dolores_server::api::{
    OpenSessionWorkspaceRequest, SaveSidecarWindowStateRequest, SessionActionRequest,
    SidecarWindowBounds, SidecarWindowPosition, SidecarWindowSettings, SidecarWindowSizeKind,
    save_sidecar_window_state_patch,
};

#[tauri::command]
pub async fn load_sidecar_window_state() -> Result<SidecarWindowSettings, String> {
    dolores_server::api::load_sidecar_window_state().await
}
#[tauri::command]
pub async fn save_sidecar_window_state(
    request: SaveSidecarWindowStateRequest,
) -> Result<(), String> {
    dolores_server::api::save_sidecar_window_state(request).await
}
#[tauri::command]
pub async fn open_session_workspace(
    state: tauri::State<'_, crate::server::SidecarServerState>,
    request: SessionActionRequest,
) -> Result<(), String> {
    let core = state.core().await?;
    crate::workspace::open_session_workspace(&core, request).await
}
#[tauri::command]
pub async fn open_session_workspace_with(
    state: tauri::State<'_, crate::server::SidecarServerState>,
    request: OpenSessionWorkspaceRequest,
) -> Result<(), String> {
    let core = state.core().await?;
    crate::workspace::open_session_workspace_with(&core, request).await
}
