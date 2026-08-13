mod commands;
mod workspace_icons;

use commands::{SidecarWindowBounds, SidecarWindowPosition, SidecarWindowSettings};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tauri::{
    AppHandle, LogicalPosition, Manager, PhysicalPosition, PhysicalSize, Runtime, State,
    WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};
use tokio::io::AsyncWriteExt;
use tokio::sync::{Mutex, Notify};

#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON};

const MAIN_WINDOW: &str = "main";
const BUBBLE_WINDOW: &str = "bubble";
const SESSION_WINDOW_PREFIX: &str = "session-";
const SESSION_DRAG_PREVIEW_WINDOW: &str = "session-drag-preview";
const MAIN_WINDOW_HEALTH_PROBE_EVENT: &str = "dolores:main-window-health-probe";
const FRONTEND_ERROR_LOG_FILE: &str = "frontend-errors.jsonl";
const FRONTEND_ERROR_LOG_MAX_BYTES: u64 = 2 * 1024 * 1024;
const MAIN_WINDOW_HEALTH_TIMEOUT: Duration = Duration::from_millis(800);
const SESSION_WINDOW_GAP: i32 = 8;
const SESSION_DRAG_TITLEBAR_CURSOR_OFFSET_Y: i32 = 24;
#[cfg(windows)]
const SESSION_DRAG_POLL_INTERVAL: Duration = Duration::from_millis(16);
static SESSION_WINDOW_LOCK: Mutex<()> = Mutex::const_new(());
static FRONTEND_ERROR_LOG_LOCK: Mutex<()> = Mutex::const_new(());
#[cfg(windows)]
static SESSION_DRAG_LOCK: Mutex<()> = Mutex::const_new(());

#[derive(Default)]
struct MainWindowHealth {
    probe_lock: Mutex<()>,
    last_ack: Mutex<Option<MainWindowHealthAck>>,
    notify: Notify,
}

#[derive(Clone)]
struct MainWindowHealthAck {
    nonce: String,
    healthy: bool,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct FrontendErrorReport {
    kind: String,
    message: String,
    stack: Option<String>,
    component_stack: Option<String>,
    window_label: String,
    url: String,
    user_agent: String,
    timestamp: String,
}

pub fn init_tracing() {
    if !cfg!(debug_assertions) {
        return;
    }
    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("dolores_sidecar_lib=debug,info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .with_target(true)
        .with_writer(std::io::stdout)
        .try_init();
}

fn set_working_directory_to_exe() {
    let Ok(executable) = std::env::current_exe() else {
        eprintln!("[sidecar] failed to resolve the current executable path");
        return;
    };
    let Some(directory) = executable.parent() else {
        eprintln!(
            "[sidecar] executable has no parent directory: {}",
            executable.display()
        );
        return;
    };
    if let Err(error) = std::env::set_current_dir(directory) {
        eprintln!(
            "[sidecar] failed to set working directory to {}: {error}",
            directory.display()
        );
    }
}

pub fn run() {
    // Installed/auto-started applications can inherit an arbitrary cwd from
    // the launcher. Normalize it before Tauri initializes so relative paths
    // and child processes consistently resolve beside the sidecar executable.
    set_working_directory_to_exe();
    tauri::Builder::default()
        .manage(commands::SidecarCoreState::default())
        .manage(MainWindowHealth::default())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            request_show_main_window(app);
        }))
        .on_menu_event(|app, event| match event.id().as_ref() {
            "bubble-show" => request_show_main_window(app),
            "bubble-reload-main" => reload_main_window(app),
            "bubble-close" => hide_bubble_window(app),
            _ => {}
        })
        .setup(|app| {
            let tray_available = setup_tray_if_available(app.handle())?;
            setup_main_window_close(app.handle(), tray_available);
            #[cfg(windows)]
            if let Some(preview) = app.get_webview_window(SESSION_DRAG_PREVIEW_WINDOW) {
                let _ = preview.set_ignore_cursor_events(true);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::answer_agent_input,
            commands::cancel_agent_input,
            commands::delete_mcp_server,
            commands::delete_model,
            commands::delete_provider,
            commands::delete_rule,
            commands::delete_session,
            commands::delete_session_resource_rule,
            commands::create_project,
            commands::detect_node_runtime,
            commands::get_session_model_settings,
            commands::get_agent_plan,
            commands::get_session_resource_settings,
            commands::interrupt_session,
            commands::install_mcp_server,
            commands::install_node_runtime,
            commands::list_rules,
            commands::list_pending_agent_input,
            commands::list_projects,
            commands::list_reference_directory,
            commands::list_child_sessions,
            commands::list_session_references,
            commands::list_sessions,
            commands::load_session_summary,
            commands::load_session_page_size,
            commands::load_settings_overview,
            commands::load_session_timeline,
            commands::load_session_timeline_before,
            commands::load_session_timeline_entries,
            commands::load_session_stream_preview,
            commands::load_subagent_timeline,
            commands::load_tool_call,
            workspace_icons::list_workspace_opener_icons,
            workspace_icons::acquire_workspace_opener_icon,
            commands::normalize_config_path,
            commands::open_session_workspace,
            commands::open_session_workspace_with,
            commands::query_tool_icons,
            commands::rename_session,
            commands::resume_session,
            commands::truncate_conversation,
            commands::save_config_yaml,
            commands::save_config_settings,
            commands::save_core_config,
            commands::save_desktop_settings,
            commands::save_sidecar_window_state,
            commands::save_mcp_server,
            commands::test_mcp_server,
            commands::save_model,
            commands::save_provider,
            commands::save_rule,
            commands::save_session_model_settings,
            commands::save_session_resource_rule,
            commands::set_default_model,
            commands::set_mcp_server_enabled,
            commands::send_user_input,
            commands::stop_session,
            commands::load_sidecar_window_state,
            ack_main_window_health,
            begin_session_window_drag,
            focus_session_window,
            open_session_window,
            popup_bubble_menu,
            report_frontend_error,
            show_main_window_recovering
        ])
        .run(tauri::generate_context!())
        .expect("failed to run Dolores Sidecar");
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SessionWindowBounds {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

#[tauri::command]
// Window operations may wait for the UI thread, so this command must not run on it.
async fn focus_session_window(app: AppHandle, session_id: String) -> Result<bool, String> {
    let label = session_window_label(&session_id)?;
    let Some(window) = app.get_webview_window(&label) else {
        return Ok(false);
    };
    window.unminimize().map_err(|error| error.to_string())?;
    window.show().map_err(|error| error.to_string())?;
    window.set_focus().map_err(|error| error.to_string())?;
    Ok(true)
}

#[tauri::command]
// Building a WebView waits for the UI thread; keep this command on Tauri's async runtime.
async fn open_session_window(app: AppHandle, session_id: String) -> Result<(), String> {
    let label = session_window_label(&session_id)?;
    if let Some(window) = app.get_webview_window(&label) {
        window.unminimize().map_err(|error| error.to_string())?;
        window.show().map_err(|error| error.to_string())?;
        window.set_focus().map_err(|error| error.to_string())?;
        return Ok(());
    }

    let main = app
        .get_webview_window(MAIN_WINDOW)
        .ok_or_else(|| "Main window is unavailable".to_string())?;
    let main_position = main.outer_position().map_err(|error| error.to_string())?;
    let main_size = main.outer_size().map_err(|error| error.to_string())?;
    let monitor = main
        .current_monitor()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "Unable to resolve the main window monitor".to_string())?;
    let work_area = monitor.work_area();
    let bounds =
        docked_session_window_bounds(main_position, main_size, work_area.position, work_area.size);

    let (window, _) = get_or_create_session_window(&app, &session_id, bounds).await?;
    window.show().map_err(|error| error.to_string())?;
    window.set_focus().map_err(|error| error.to_string())?;
    Ok(())
}

async fn get_or_create_session_window(
    app: &AppHandle,
    session_id: &str,
    bounds: SessionWindowBounds,
) -> Result<(WebviewWindow, bool), String> {
    let _guard = SESSION_WINDOW_LOCK.lock().await;
    let label = session_window_label(session_id)?;
    if let Some(window) = app.get_webview_window(&label) {
        return Ok((window, false));
    }

    let window = WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()))
        .title("Dolores Session")
        .inner_size(bounds.width as f64, bounds.height as f64)
        .min_inner_size(360.0, 480.0)
        .always_on_top(true)
        .decorations(false)
        .transparent(true)
        .resizable(true)
        .focused(false)
        .visible(false)
        .build()
        .map_err(|error| error.to_string())?;
    window
        .set_size(PhysicalSize::new(bounds.width, bounds.height))
        .map_err(|error| error.to_string())?;
    window
        .set_position(PhysicalPosition::new(bounds.x, bounds.y))
        .map_err(|error| error.to_string())?;
    Ok((window, true))
}

#[cfg(windows)]
#[tauri::command]
async fn begin_session_window_drag(app: AppHandle, session_id: String) -> Result<bool, String> {
    let _drag_guard = SESSION_DRAG_LOCK.lock().await;
    let label = session_window_label(&session_id)?;
    let main = app
        .get_webview_window(MAIN_WINDOW)
        .ok_or_else(|| "Main window is unavailable".to_string())?;
    let preview = app
        .get_webview_window(SESSION_DRAG_PREVIEW_WINDOW)
        .ok_or_else(|| "Session drag preview window is unavailable".to_string())?;
    preview
        .set_ignore_cursor_events(true)
        .map_err(|error| error.to_string())?;
    let mut cleanup = SessionWindowDragCleanup {
        app: app.clone(),
        preview: preview.clone(),
        session_window_label: label.clone(),
        close_created_window: false,
        preserve_session_window: false,
    };

    let main_position = main.outer_position().map_err(|error| error.to_string())?;
    let main_size = main.outer_size().map_err(|error| error.to_string())?;
    let mut was_outside = false;
    let mut last_preview_bounds = None;

    loop {
        let cursor = physical_cursor_position(&app)?;
        let outside = is_physical_point_outside_bounds(cursor, main_position, main_size);

        if key_is_down(VK_ESCAPE.0 as i32) {
            return Ok(false);
        }

        if was_outside && !outside {
            return Ok(false);
        }

        let bounds = if outside {
            let monitor = main
                .monitor_from_point(cursor.x as f64, cursor.y as f64)
                .map_err(|error| error.to_string())?
                .or_else(|| main.current_monitor().ok().flatten())
                .ok_or_else(|| "Unable to resolve the cursor monitor".to_string())?;
            let work_area = monitor.work_area();
            let bounds = dragged_session_window_bounds(
                cursor,
                main_size,
                work_area.position,
                work_area.size,
            );

            if last_preview_bounds != Some(bounds) {
                set_window_bounds(&preview, bounds)?;
                last_preview_bounds = Some(bounds);
            }
            if !was_outside {
                preview.show().map_err(|error| error.to_string())?;
            }
            Some(bounds)
        } else {
            if was_outside {
                let _ = preview.hide();
            }
            None
        };

        if !key_is_down(VK_LBUTTON.0 as i32) {
            if let Some(bounds) = bounds {
                cleanup.close_created_window |= app.get_webview_window(&label).is_none();
                let result = place_dragged_session_window(&app, &session_id, bounds).await;
                if let Err(error) = result {
                    return Err(error);
                }
                cleanup.preserve_session_window = true;
                return Ok(true);
            }

            return Ok(false);
        }

        was_outside = outside;
        tokio::time::sleep(SESSION_DRAG_POLL_INTERVAL).await;
    }
}

#[cfg(not(windows))]
#[tauri::command]
async fn begin_session_window_drag(_app: AppHandle, _session_id: String) -> Result<bool, String> {
    Err("Dragging sessions outside the main window is only supported on Windows".to_string())
}

#[cfg(windows)]
async fn place_dragged_session_window(
    app: &AppHandle,
    session_id: &str,
    bounds: SessionWindowBounds,
) -> Result<(), String> {
    let (window, _) = get_or_create_session_window(app, session_id, bounds).await?;
    set_window_bounds(&window, bounds)?;
    window
        .set_ignore_cursor_events(false)
        .map_err(|error| error.to_string())?;
    window.show().map_err(|error| error.to_string())?;
    window.set_focus().map_err(|error| error.to_string())?;
    Ok(())
}

fn set_window_bounds(window: &WebviewWindow, bounds: SessionWindowBounds) -> Result<(), String> {
    window
        .set_size(PhysicalSize::new(bounds.width, bounds.height))
        .map_err(|error| error.to_string())?;
    window
        .set_position(PhysicalPosition::new(bounds.x, bounds.y))
        .map_err(|error| error.to_string())
}

#[cfg(windows)]
struct SessionWindowDragCleanup {
    app: AppHandle,
    preview: WebviewWindow,
    session_window_label: String,
    close_created_window: bool,
    preserve_session_window: bool,
}

#[cfg(windows)]
impl Drop for SessionWindowDragCleanup {
    fn drop(&mut self) {
        let _ = self.preview.hide();
        if self.close_created_window && !self.preserve_session_window {
            if let Some(window) = self.app.get_webview_window(&self.session_window_label) {
                let _ = window.close();
            }
        }
    }
}

#[cfg(windows)]
fn physical_cursor_position(app: &AppHandle) -> Result<PhysicalPosition<i32>, String> {
    let position = app.cursor_position().map_err(|error| error.to_string())?;
    Ok(PhysicalPosition::new(
        position.x.round() as i32,
        position.y.round() as i32,
    ))
}

#[cfg(windows)]
fn key_is_down(virtual_key: i32) -> bool {
    unsafe { GetAsyncKeyState(virtual_key) as u16 & 0x8000 != 0 }
}

fn session_window_label(session_id: &str) -> Result<String, String> {
    let session_id = session_id.trim();
    if session_id.is_empty() {
        return Err("Session id is required".to_string());
    }
    if session_id.len() > 128
        || !session_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err("Session id cannot be used as a window label".to_string());
    }
    Ok(format!("{SESSION_WINDOW_PREFIX}{session_id}"))
}

fn docked_session_window_bounds(
    main_position: PhysicalPosition<i32>,
    main_size: PhysicalSize<u32>,
    work_position: PhysicalPosition<i32>,
    work_size: PhysicalSize<u32>,
) -> SessionWindowBounds {
    let work_left = i64::from(work_position.x);
    let work_top = i64::from(work_position.y);
    let work_right = work_left + i64::from(work_size.width);
    let work_bottom = work_top + i64::from(work_size.height);
    let main_left = i64::from(main_position.x);
    let main_right = main_left + i64::from(main_size.width);
    let left_space = (main_left - work_left).max(0);
    let right_space = (work_right - main_right).max(0);
    let dock_right = right_space >= left_space;
    let width = main_size.width.min(work_size.width);
    let height = main_size.height.max(480).min(work_size.height);
    let raw_x = if dock_right {
        main_right + i64::from(SESSION_WINDOW_GAP)
    } else {
        main_left - i64::from(width) - i64::from(SESSION_WINDOW_GAP)
    };
    let max_x = work_right - i64::from(width);
    let max_y = work_bottom - i64::from(height);
    SessionWindowBounds {
        x: raw_x.clamp(work_left, max_x) as i32,
        y: i64::from(main_position.y).clamp(work_top, max_y) as i32,
        width,
        height,
    }
}

fn dragged_session_window_bounds(
    cursor: PhysicalPosition<i32>,
    main_size: PhysicalSize<u32>,
    work_position: PhysicalPosition<i32>,
    work_size: PhysicalSize<u32>,
) -> SessionWindowBounds {
    let work_left = i64::from(work_position.x);
    let work_top = i64::from(work_position.y);
    let width = main_size.width.min(work_size.width);
    let height = main_size.height.max(480).min(work_size.height);
    let max_x = work_left + i64::from(work_size.width.saturating_sub(width));
    let max_y = work_top + i64::from(work_size.height.saturating_sub(height));
    let x = (i64::from(cursor.x) - i64::from(width / 2)).clamp(work_left, max_x);
    let y = (i64::from(cursor.y) - i64::from(SESSION_DRAG_TITLEBAR_CURSOR_OFFSET_Y))
        .clamp(work_top, max_y);
    SessionWindowBounds {
        x: x as i32,
        y: y as i32,
        width,
        height,
    }
}

fn is_physical_point_outside_bounds(
    point: PhysicalPosition<i32>,
    bounds_position: PhysicalPosition<i32>,
    bounds_size: PhysicalSize<u32>,
) -> bool {
    let x = i64::from(point.x);
    let y = i64::from(point.y);
    let left = i64::from(bounds_position.x);
    let top = i64::from(bounds_position.y);
    x < left
        || y < top
        || x >= left + i64::from(bounds_size.width)
        || y >= top + i64::from(bounds_size.height)
}

#[tauri::command]
async fn ack_main_window_health(
    state: State<'_, MainWindowHealth>,
    nonce: String,
    healthy: bool,
) -> Result<(), String> {
    *state.last_ack.lock().await = Some(MainWindowHealthAck { nonce, healthy });
    state.notify.notify_one();
    Ok(())
}

#[tauri::command]
async fn show_main_window_recovering(
    app: AppHandle,
    state: State<'_, MainWindowHealth>,
) -> Result<bool, String> {
    show_main_window_with_recovery(&app, state.inner()).await
}

#[tauri::command]
async fn report_frontend_error(
    app: AppHandle,
    mut report: FrontendErrorReport,
) -> Result<(), String> {
    const MAX_MESSAGE_CHARS: usize = 8 * 1024;
    const MAX_DETAIL_CHARS: usize = 32 * 1024;

    report.kind = truncate_chars(report.kind, 64);
    report.message = truncate_chars(report.message, MAX_MESSAGE_CHARS);
    report.stack = report
        .stack
        .map(|value| truncate_chars(value, MAX_DETAIL_CHARS));
    report.component_stack = report
        .component_stack
        .map(|value| truncate_chars(value, MAX_DETAIL_CHARS));
    report.window_label = truncate_chars(report.window_label, 128);
    report.url = truncate_chars(report.url, 2 * 1024);
    report.user_agent = truncate_chars(report.user_agent, 2 * 1024);
    report.timestamp = truncate_chars(report.timestamp, 128);

    tracing::error!(
        kind = %report.kind,
        window = %report.window_label,
        message = %report.message,
        "frontend error"
    );

    persist_frontend_error_report(&app, &report).await
}

async fn persist_frontend_error_report<R: Runtime>(
    app: &AppHandle<R>,
    report: &FrontendErrorReport,
) -> Result<(), String> {
    let _guard = FRONTEND_ERROR_LOG_LOCK.lock().await;
    let log_dir = app
        .path()
        .app_log_dir()
        .map_err(|error| error.to_string())?;
    tokio::fs::create_dir_all(&log_dir)
        .await
        .map_err(|error| error.to_string())?;
    let log_path = log_dir.join(FRONTEND_ERROR_LOG_FILE);
    if tokio::fs::metadata(&log_path)
        .await
        .is_ok_and(|metadata| metadata.len() >= FRONTEND_ERROR_LOG_MAX_BYTES)
    {
        let previous_path = log_dir.join(format!("{FRONTEND_ERROR_LOG_FILE}.old"));
        let _ = tokio::fs::remove_file(&previous_path).await;
        tokio::fs::rename(&log_path, previous_path)
            .await
            .map_err(|error| error.to_string())?;
    }

    let mut line = serde_json::to_vec(&report).map_err(|error| error.to_string())?;
    line.push(b'\n');
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
        .await
        .map_err(|error| error.to_string())?;
    file.write_all(&line)
        .await
        .map_err(|error| error.to_string())
}

fn truncate_chars(value: String, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        value
    } else {
        value.chars().take(max_chars).collect()
    }
}

async fn probe_main_window<R: Runtime>(main: &WebviewWindow<R>, health: &MainWindowHealth) -> bool {
    let _probe_guard = health.probe_lock.lock().await;
    let nonce = uuid::Uuid::now_v7().to_string();
    *health.last_ack.lock().await = None;

    let event_name = serde_json::to_string(MAIN_WINDOW_HEALTH_PROBE_EVENT)
        .expect("health probe event name must serialize");
    let encoded_nonce = serde_json::to_string(&nonce).expect("health probe nonce must serialize");
    let script = format!(
        "window.dispatchEvent(new CustomEvent({event_name}, {{ detail: {encoded_nonce} }}));"
    );
    if let Err(error) = main.eval(&script) {
        tracing::warn!("failed to send main window health probe: {error}");
        return false;
    }

    let wait_for_ack = async {
        loop {
            if let Some(ack) = health.last_ack.lock().await.clone()
                && ack.nonce == nonce
            {
                return ack.healthy;
            }
            health.notify.notified().await;
        }
    };
    tokio::time::timeout(MAIN_WINDOW_HEALTH_TIMEOUT, wait_for_ack)
        .await
        .unwrap_or(false)
}

async fn show_main_window_with_recovery<R: Runtime>(
    app: &AppHandle<R>,
    health: &MainWindowHealth,
) -> Result<bool, String> {
    let main = app
        .get_webview_window(MAIN_WINDOW)
        .ok_or_else(|| "Main window is unavailable".to_string())?;
    let healthy = probe_main_window(&main, health).await;
    if !healthy {
        tracing::warn!("main window health probe failed; reloading its WebView");
        let report = FrontendErrorReport {
            kind: "main-window-health".to_string(),
            message: "Main window health probe failed; reloading its WebView".to_string(),
            stack: None,
            component_stack: None,
            window_label: MAIN_WINDOW.to_string(),
            url: String::new(),
            user_agent: String::new(),
            timestamp: chrono::Utc::now().to_rfc3339(),
        };
        if let Err(error) = persist_frontend_error_report(app, &report).await {
            tracing::warn!("failed to persist main window recovery report: {error}");
        }
        main.reload().map_err(|error| error.to_string())?;
    }
    main.unminimize().map_err(|error| error.to_string())?;
    main.show().map_err(|error| error.to_string())?;
    main.set_focus().map_err(|error| error.to_string())?;
    if let Some(bubble) = app.get_webview_window(BUBBLE_WINDOW) {
        save_bubble_position(&bubble);
        let _ = bubble.hide();
    }
    save_main_window_state(&main, "main");
    Ok(!healthy)
}

fn request_show_main_window<R: Runtime>(app: &AppHandle<R>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let health = app.state::<MainWindowHealth>();
        if let Err(error) = show_main_window_with_recovery(&app, health.inner()).await {
            tracing::warn!("failed to show main window: {error}");
        }
    });
}

fn reload_main_window<R: Runtime>(app: &AppHandle<R>) {
    let Some(main) = app.get_webview_window(MAIN_WINDOW) else {
        return;
    };
    if let Err(error) = main.reload() {
        tracing::warn!("failed to reload main window: {error}");
        return;
    }
    if let Err(error) = main
        .unminimize()
        .and_then(|_| main.show())
        .and_then(|_| main.set_focus())
    {
        tracing::warn!("failed to show reloaded main window: {error}");
        return;
    }
    if let Some(bubble) = app.get_webview_window(BUBBLE_WINDOW) {
        save_bubble_position(&bubble);
        let _ = bubble.hide();
    }
    save_main_window_state(&main, "main");
}

#[tauri::command]
fn popup_bubble_menu(window: WebviewWindow, x: f64, y: f64) -> Result<(), String> {
    let show = MenuItem::with_id(&window, "bubble-show", "Show", true, None::<&str>)
        .map_err(|error| error.to_string())?;
    let reload = MenuItem::with_id(
        &window,
        "bubble-reload-main",
        "Reload main window",
        true,
        None::<&str>,
    )
    .map_err(|error| error.to_string())?;
    let close = MenuItem::with_id(&window, "bubble-close", "Close", true, None::<&str>)
        .map_err(|error| error.to_string())?;
    let menu =
        Menu::with_items(&window, &[&show, &reload, &close]).map_err(|error| error.to_string())?;
    window
        .popup_menu_at(&menu, LogicalPosition::new(x, y))
        .map_err(|error| error.to_string())
}

fn setup_tray<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "show", "Show", true, None::<&str>)?;
    let bubble = MenuItem::with_id(app, "bubble", "Collapse to bubble", true, None::<&str>)?;
    let reload = MenuItem::with_id(app, "reload-main", "Reload main window", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &bubble, &reload, &quit])?;
    let icon = app
        .default_window_icon()
        .cloned()
        .expect("Dolores Sidecar should have a default window icon");

    TrayIconBuilder::new()
        .tooltip("Dolores")
        .icon(icon)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => request_show_main_window(app),
            "bubble" => show_bubble_window(app),
            "reload-main" => reload_main_window(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                request_show_main_window(tray.app_handle());
            }
        })
        .build(app)?;

    Ok(())
}

fn setup_tray_if_available<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<bool> {
    #[cfg(target_os = "linux")]
    if !linux_appindicator_available() {
        tracing::warn!(
            "system tray disabled: install libayatana-appindicator3 or libappindicator3 to enable it"
        );
        return Ok(false);
    }

    setup_tray(app)?;
    Ok(true)
}

#[cfg(target_os = "linux")]
fn linux_appindicator_available() -> bool {
    [
        "libayatana-appindicator3.so.1",
        "libappindicator3.so.1",
        "libayatana-appindicator3.so",
        "libappindicator3.so",
    ]
    .iter()
    .any(|&library| unsafe { libloading::Library::new(library).is_ok() })
}

fn setup_main_window_close<R: Runtime>(app: &AppHandle<R>, close_to_tray: bool) {
    if let Some(main) = app.get_webview_window(MAIN_WINDOW) {
        let app = app.clone();
        main.on_window_event(move |event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if close_to_tray {
                    api.prevent_close();
                    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
                        let _ = window.hide();
                    }
                } else {
                    app.exit(0);
                }
            }
        });
    }
}

fn hide_bubble_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(bubble) = app.get_webview_window(BUBBLE_WINDOW) {
        save_bubble_position(&bubble);
        let _ = bubble.hide();
    }
}

fn show_bubble_window<R: Runtime>(app: &AppHandle<R>) {
    let Some(bubble) = app.get_webview_window(BUBBLE_WINDOW) else {
        return;
    };

    if let Some(main) = app.get_webview_window(MAIN_WINDOW) {
        save_main_window_state(&main, "bubble");
        let _ = main.hide();
    }

    let _ = bubble.show();
    let _ = bubble.set_focus();
    save_bubble_position(&bubble);
}

fn save_main_window_state<R: Runtime>(window: &WebviewWindow<R>, mode: &str) {
    let position = window.outer_position().ok();
    let size = window.outer_size().ok();
    let maximized = window.is_maximized().ok();
    let main = match (position, size, maximized) {
        (Some(position), Some(size), Some(false)) => Some(SidecarWindowBounds {
            x: position.x,
            y: position.y,
            width: size.width,
            height: size.height,
        }),
        _ => None,
    };
    let state = SidecarWindowSettings {
        mode: Some(mode.to_string()),
        main,
        main_maximized: maximized,
        bubble_position: None,
    };
    tauri::async_runtime::spawn(async move {
        let _ = commands::save_sidecar_window_state_patch(state).await;
    });
}

fn save_bubble_position<R: Runtime>(window: &WebviewWindow<R>) {
    let Some(position) = window.outer_position().ok() else {
        return;
    };
    let state = SidecarWindowSettings {
        mode: None,
        main: None,
        main_maximized: None,
        bubble_position: Some(SidecarWindowPosition {
            x: position.x,
            y: position.y,
        }),
    };
    tauri::async_runtime::spawn(async move {
        let _ = commands::save_sidecar_window_state_patch(state).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docks_session_window_to_the_right_of_a_left_sidecar() {
        let bounds = docked_session_window_bounds(
            PhysicalPosition::new(0, 40),
            PhysicalSize::new(480, 900),
            PhysicalPosition::new(0, 0),
            PhysicalSize::new(1920, 1080),
        );

        assert_eq!((bounds.x, bounds.y), (488, 40));
        assert_eq!((bounds.width, bounds.height), (480, 900));
    }

    #[test]
    fn docks_session_window_to_the_left_of_a_right_sidecar() {
        let bounds = docked_session_window_bounds(
            PhysicalPosition::new(1440, 40),
            PhysicalSize::new(480, 900),
            PhysicalPosition::new(0, 0),
            PhysicalSize::new(1920, 1080),
        );

        assert_eq!((bounds.x, bounds.y), (952, 40));
        assert_eq!((bounds.width, bounds.height), (480, 900));
    }

    #[test]
    fn clips_the_inherited_session_size_to_the_monitor_work_area() {
        let bounds = docked_session_window_bounds(
            PhysicalPosition::new(0, 0),
            PhysicalSize::new(1200, 900),
            PhysicalPosition::new(0, 0),
            PhysicalSize::new(1000, 800),
        );

        assert_eq!((bounds.x, bounds.y), (0, 0));
        assert_eq!((bounds.width, bounds.height), (1000, 800));
    }

    #[test]
    fn session_window_labels_are_deterministic_and_reject_unsafe_ids() {
        assert_eq!(
            session_window_label("019f-session_1").unwrap(),
            "session-019f-session_1"
        );
        assert!(session_window_label("session/with/slashes").is_err());
    }

    #[test]
    fn dragged_session_window_centers_its_titlebar_under_the_cursor() {
        let bounds = dragged_session_window_bounds(
            PhysicalPosition::new(900, 100),
            PhysicalSize::new(480, 900),
            PhysicalPosition::new(0, 0),
            PhysicalSize::new(1920, 1080),
        );

        assert_eq!((bounds.x, bounds.y), (660, 76));
        assert_eq!((bounds.width, bounds.height), (480, 900));
    }

    #[test]
    fn dragged_session_window_clamps_to_a_negative_monitor_work_area() {
        let bounds = dragged_session_window_bounds(
            PhysicalPosition::new(-20, -190),
            PhysicalSize::new(480, 1000),
            PhysicalPosition::new(-1280, -200),
            PhysicalSize::new(1280, 960),
        );

        assert_eq!((bounds.x, bounds.y), (-480, -200));
        assert_eq!((bounds.width, bounds.height), (480, 960));
    }

    #[test]
    fn main_window_hit_testing_supports_negative_coordinates() {
        let position = PhysicalPosition::new(-800, -200);
        let size = PhysicalSize::new(800, 1000);

        assert!(!is_physical_point_outside_bounds(
            PhysicalPosition::new(-1, 0),
            position,
            size,
        ));
        assert!(is_physical_point_outside_bounds(
            PhysicalPosition::new(0, 0),
            position,
            size,
        ));
    }

    #[test]
    fn frontend_log_values_are_truncated_by_unicode_character() {
        assert_eq!(truncate_chars("abc".to_string(), 3), "abc");
        assert_eq!(truncate_chars("a界🙂z".to_string(), 3), "a界🙂");
        assert_eq!(truncate_chars("value".to_string(), 0), "");
    }
}
