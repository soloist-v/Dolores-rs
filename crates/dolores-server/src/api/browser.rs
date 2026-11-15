use super::*;

pub async fn get_session_browser(
    state: &Application,
    session_id: String,
) -> Result<crate::BrowserState, String> {
    core_service(state)
        .await
        .map_err(format_command_error)?
        .session_browser_state(session_id.trim())
        .await
        .map_err(format_command_error)
}
pub async fn show_session_browser(
    state: &Application,
    session_id: String,
) -> Result<crate::BrowserState, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    // Keep root loading and the native window operation owned if HTTP disconnects.
    tokio::spawn(async move { service.show_session_browser(session_id.trim()).await })
        .await
        .map_err(|error| error.to_string())?
        .map_err(format_command_error)
}
pub async fn close_session_browser(
    state: &Application,
    session_id: String,
) -> Result<crate::BrowserState, String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    tokio::spawn(async move { service.close_session_browser(session_id.trim()).await })
        .await
        .map_err(|error| error.to_string())?
        .map_err(format_command_error)
}
