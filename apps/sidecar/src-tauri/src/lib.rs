mod bubble_window;
mod commands;
#[cfg(target_os = "linux")]
mod linux_bubble;
#[cfg(target_os = "linux")]
mod linux_bubble_render;
mod server;
mod window_bounds;
mod workspace;
mod workspace_icons;

use commands::{SidecarWindowPosition, SidecarWindowSettings};
use serde::{Deserialize, Serialize};
#[cfg(target_os = "linux")]
use std::collections::HashMap;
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

#[derive(Default)]
struct BubbleWindowHealth(MainWindowHealth);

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

#[cfg(target_os = "linux")]
pub fn configure_linux_window_backend() {
    configure_linux_webkit_renderer();

    let xwayland_is_available =
        std::env::var_os("WAYLAND_DISPLAY").is_some() && std::env::var_os("DISPLAY").is_some();
    let wayland_was_requested = std::env::var("DOLORES_LINUX_BACKEND")
        .is_ok_and(|backend| backend.eq_ignore_ascii_case("wayland"));
    if wayland_was_requested || !xwayland_is_available {
        return;
    }

    // Wayland deliberately prevents clients from restoring absolute top-level
    // window positions. Dolores needs that capability for its sidecar and bubble.
    // This runs at process startup, before Tauri or its worker threads exist.
    unsafe {
        std::env::set_var("GDK_BACKEND", "x11");
        std::env::set_var("WINIT_UNIX_BACKEND", "x11");
        // Some desktop launchers export EGL_PLATFORM=wayland even when the
        // application is deliberately using XWayland. Keep EGL aligned with
        // GTK and tao so WebKitGTK does not enter the Wayland GBM path.
        std::env::set_var("EGL_PLATFORM", "x11");
    }
}

#[cfg(target_os = "linux")]
fn configure_linux_webkit_renderer() {
    // WebKitGTK's DMA-BUF renderer is unreliable for transparent Tauri
    // windows on several NVIDIA/Wayland combinations and reports a black
    // surface after failing to allocate a GBM buffer. The shared-memory
    // renderer avoids GBM allocation failures; Linux main/session windows use
    // opaque surfaces and the bubble is painted natively without WebKit.
    let force_dmabuf = std::env::var("DOLORES_WEBKIT_DMABUF")
        .is_ok_and(|value| matches!(value.to_ascii_lowercase().as_str(), "1" | "true" | "on"));
    if force_dmabuf {
        unsafe {
            std::env::remove_var("WEBKIT_DISABLE_DMABUF_RENDERER");
        }
        return;
    }
    unsafe {
        if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
            std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub fn configure_linux_window_backend() {}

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
        .manage(server::SidecarServerState::default())
        .manage(MainWindowHealth::default())
        .manage(BubbleWindowHealth::default())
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
            let server_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                if let Err(error) = server_app
                    .state::<server::SidecarServerState>()
                    .start()
                    .await
                {
                    tracing::error!(%error, "Failed to start embedded Dolores server");
                }
            });
            let tray_available = setup_tray_if_available(app.handle())?;
            setup_main_window_close(app.handle(), tray_available);
            prepare_linux_bubble_window(app.handle())?;
            enforce_always_on_top(app.handle())?;
            #[cfg(windows)]
            if let Some(preview) = app.get_webview_window(SESSION_DRAG_PREVIEW_WINDOW) {
                let _ = preview.set_ignore_cursor_events(true);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            server::server_connection_info,
            workspace_icons::list_workspace_opener_icons,
            workspace_icons::acquire_workspace_opener_icon,
            commands::open_session_workspace,
            commands::open_session_workspace_with,
            commands::save_sidecar_window_state,
            commands::load_sidecar_window_state,
            restore_main_window_state,
            ack_main_window_health,
            ack_bubble_window_health,
            enter_bubble_mode,
            begin_session_window_drag,
            focus_session_window,
            open_session_window,
            popup_bubble_menu,
            sync_bubble_state,
            report_frontend_error,
            show_main_window_recovering
        ])
        .build(tauri::generate_context!())
        .expect("failed to build Dolores Sidecar")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                tauri::async_runtime::block_on(
                    app.state::<server::SidecarServerState>().shutdown(),
                );
            }
        });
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
        // WebKitGTK transparent surfaces can lose unchanged content on hover.
        .transparent(!cfg!(target_os = "linux"))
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
async fn ack_bubble_window_health(
    state: State<'_, BubbleWindowHealth>,
    nonce: String,
    healthy: bool,
) -> Result<(), String> {
    *state.0.last_ack.lock().await = Some(MainWindowHealthAck { nonce, healthy });
    state.0.notify.notify_one();
    Ok(())
}

#[tauri::command]
async fn enter_bubble_mode(
    app: AppHandle,
    anchor: Option<LogicalPosition<f64>>,
) -> Result<SidecarWindowSettings, String> {
    bubble_window::enter(&app, anchor).await
}

#[tauri::command]
async fn restore_main_window_state(app: AppHandle) -> Result<SidecarWindowSettings, String> {
    let _transition = bubble_window::MODE_LOCK.lock().await;
    let main = app
        .get_webview_window(MAIN_WINDOW)
        .ok_or("Main window is unavailable")?;
    restore_main_window_bounds(&main).await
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
    probe_window(main, health, MAIN_WINDOW_HEALTH_PROBE_EVENT).await
}

async fn probe_window<R: Runtime>(
    main: &WebviewWindow<R>,
    health: &MainWindowHealth,
    event: &str,
) -> bool {
    let _probe_guard = health.probe_lock.lock().await;
    let nonce = uuid::Uuid::now_v7().to_string();
    *health.last_ack.lock().await = None;

    let event_name = serde_json::to_string(event).expect("health probe event name must serialize");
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

#[cfg(windows)]
async fn ensure_bubble_ready<R: Runtime>(
    app: &AppHandle<R>,
    bubble: &WebviewWindow<R>,
) -> Result<(), String> {
    let health = app.state::<BubbleWindowHealth>();
    if probe_window(bubble, &health.0, "dolores:bubble-window-health-probe").await {
        return Ok(());
    }
    // A WebView created hidden may not have completed its first render yet.
    bubble.reload().map_err(|error| error.to_string())?;
    for _ in 0..4 {
        tokio::time::sleep(Duration::from_millis(150)).await;
        if probe_window(bubble, &health.0, "dolores:bubble-window-health-probe").await {
            return Ok(());
        }
    }
    Err("Bubble did not finish rendering; the main window has been kept visible.".to_string())
}

async fn show_main_window_with_recovery<R: Runtime>(
    app: &AppHandle<R>,
    health: &MainWindowHealth,
) -> Result<bool, String> {
    let _transition = bubble_window::MODE_LOCK.lock().await;
    let main = app
        .get_webview_window(MAIN_WINDOW)
        .ok_or_else(|| "Main window is unavailable".to_string())?;
    // Commit the destination mode before any reload can mount the startup
    // restore logic; otherwise it can read 'bubble' and hide the main again.
    commands::save_sidecar_window_state_patch(SidecarWindowSettings {
        mode: Some("main".to_string()),
        ..Default::default()
    })
    .await
    .map_err(|error| error.to_string())?;
    restore_main_window_bounds(&main).await?;
    main.set_always_on_top(true)
        .map_err(|error| error.to_string())?;
    main.unminimize().map_err(|error| error.to_string())?;
    main.show().map_err(|error| error.to_string())?;
    main.set_focus().map_err(|error| error.to_string())?;
    // WebView2 can throttle JS in hidden windows; probe after showing it.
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
    main.set_always_on_top(true)
        .map_err(|error| error.to_string())?;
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

async fn restore_main_window_bounds<R: Runtime>(
    main: &WebviewWindow<R>,
) -> Result<SidecarWindowSettings, String> {
    let mut persisted = commands::load_sidecar_window_state().await?;
    // Legacy frame offsets must be measured on the normal, non-maximized window.
    main.unmaximize().map_err(|error| error.to_string())?;
    if let Some(bounds) = persisted.main.take() {
        persisted.main = Some(window_bounds::restore(main, bounds).await?);
    }
    if persisted.main_maximized == Some(true) {
        main.maximize().map_err(|error| error.to_string())?;
    }
    Ok(persisted)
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
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _transition = bubble_window::MODE_LOCK.lock().await;
        if let Err(error) = commands::save_sidecar_window_state_patch(SidecarWindowSettings {
            mode: Some("main".to_string()),
            ..Default::default()
        })
        .await
        {
            tracing::warn!("failed to save mode before reloading main: {error}");
            return;
        }
        reload_main_window_now(&app);
    });
}

fn reload_main_window_now<R: Runtime>(app: &AppHandle<R>) {
    let Some(main) = app.get_webview_window(MAIN_WINDOW) else {
        return;
    };
    if let Err(error) = main.reload() {
        tracing::warn!("failed to reload main window: {error}");
        return;
    }
    if let Err(error) = main
        .set_always_on_top(true)
        .and_then(|_| main.unminimize())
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
    show_bubble_menu(&window, x, y)
}

fn show_bubble_menu<R: Runtime>(window: &WebviewWindow<R>, x: f64, y: f64) -> Result<(), String> {
    let show = MenuItem::with_id(window, "bubble-show", "Show", true, None::<&str>)
        .map_err(|error| error.to_string())?;
    let reload = MenuItem::with_id(
        window,
        "bubble-reload-main",
        "Reload main window",
        true,
        None::<&str>,
    )
    .map_err(|error| error.to_string())?;
    let close = MenuItem::with_id(window, "bubble-close", "Close", true, None::<&str>)
        .map_err(|error| error.to_string())?;
    let menu =
        Menu::with_items(window, &[&show, &reload, &close]).map_err(|error| error.to_string())?;
    window
        .popup_menu_at(&menu, LogicalPosition::new(x, y))
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn sync_bubble_state(app: AppHandle, running: bool) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    linux_bubble::update(&app, running).map_err(|error| error.to_string())?;
    #[cfg(not(target_os = "linux"))]
    let _ = (app, running);
    Ok(())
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
        return match setup_linux_status_notifier(app) {
            Ok(()) => {
                tracing::info!("using the D-Bus StatusNotifier system tray fallback");
                Ok(true)
            }
            Err(error) => {
                tracing::warn!(
                    "system tray unavailable: AppIndicator is not installed and the D-Bus fallback failed: {error}"
                );
                Ok(false)
            }
        };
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

#[cfg(target_os = "linux")]
type LinuxIconPixmap = (i32, i32, Vec<u8>);

#[cfg(target_os = "linux")]
type LinuxMenuProperties = HashMap<String, zbus::zvariant::OwnedValue>;

#[cfg(target_os = "linux")]
#[derive(Serialize, zbus::zvariant::Type)]
struct LinuxMenuLayout(i32, LinuxMenuProperties, Vec<zbus::zvariant::OwnedValue>);

#[cfg(target_os = "linux")]
const LINUX_MENU_PATH: &str = "/MenuBar";

#[cfg(target_os = "linux")]
const LINUX_MENU_ITEM_IDS: [i32; 4] = [1, 2, 3, 4];

#[cfg(target_os = "linux")]
struct LinuxStatusNotifierConnection {
    _connection: zbus::blocking::Connection,
}

#[cfg(target_os = "linux")]
struct LinuxStatusNotifier<R: Runtime> {
    app: AppHandle<R>,
    icon_pixmaps: Vec<LinuxIconPixmap>,
}

#[cfg(target_os = "linux")]
#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl<R: Runtime> LinuxStatusNotifier<R> {
    #[zbus(name = "ContextMenu")]
    fn context_menu(&self, _x: i32, _y: i32) {}

    #[zbus(name = "Activate")]
    fn activate(&self, _x: i32, _y: i32) {
        request_show_main_window(&self.app);
    }

    #[zbus(name = "SecondaryActivate")]
    fn secondary_activate(&self, _x: i32, _y: i32) {
        request_show_main_window(&self.app);
    }

    #[zbus(name = "Scroll")]
    fn scroll(&self, _delta: i32, _orientation: &str) {}

    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn id(&self) -> &str {
        "dolores"
    }

    #[zbus(property)]
    fn title(&self) -> &str {
        "Dolores"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }

    #[zbus(property)]
    fn window_id(&self) -> u32 {
        0
    }

    #[zbus(property)]
    fn icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<LinuxIconPixmap> {
        self.icon_pixmaps.clone()
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn menu(&self) -> zbus::zvariant::ObjectPath<'static> {
        zbus::zvariant::ObjectPath::from_static_str_unchecked(LINUX_MENU_PATH)
    }

    #[zbus(property)]
    fn tool_tip(&self) -> (String, Vec<LinuxIconPixmap>, String, String) {
        (
            String::new(),
            self.icon_pixmaps.clone(),
            "Dolores".to_string(),
            "Dolores Sidecar".to_string(),
        )
    }
}

#[cfg(target_os = "linux")]
struct LinuxStatusNotifierMenu<R: Runtime> {
    app: AppHandle<R>,
}

#[cfg(target_os = "linux")]
#[zbus::interface(name = "com.canonical.dbusmenu")]
impl<R: Runtime> LinuxStatusNotifierMenu<R> {
    #[zbus(name = "GetLayout")]
    fn get_layout(
        &self,
        parent_id: i32,
        _recursion_depth: i32,
        property_names: Vec<String>,
    ) -> zbus::fdo::Result<(u32, LinuxMenuLayout)> {
        let layout = linux_menu_layout(parent_id, &property_names)
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs("Unknown menu item".to_string()))?;
        Ok((1, layout))
    }

    #[zbus(name = "GetGroupProperties")]
    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        property_names: Vec<String>,
    ) -> Vec<(i32, LinuxMenuProperties)> {
        ids.into_iter()
            .filter_map(|id| {
                linux_menu_properties(id, &property_names).map(|properties| (id, properties))
            })
            .collect()
    }

    #[zbus(name = "GetProperty")]
    fn get_property(&self, id: i32, name: &str) -> zbus::fdo::Result<zbus::zvariant::OwnedValue> {
        linux_menu_properties(id, &[name.to_string()])
            .and_then(|mut properties| properties.remove(name))
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs("Unknown menu property".to_string()))
    }

    #[zbus(name = "Event")]
    fn event(&self, id: i32, event_id: &str, _data: zbus::zvariant::OwnedValue, _timestamp: u32) {
        if event_id == "clicked" {
            activate_linux_menu_item(&self.app, id);
        }
    }

    #[zbus(name = "EventGroup")]
    fn event_group(&self, events: Vec<(i32, String, zbus::zvariant::OwnedValue, u32)>) -> Vec<i32> {
        let mut rejected = Vec::new();
        for (id, event_id, _data, _timestamp) in events {
            if event_id == "clicked" && linux_menu_item_exists(id) {
                activate_linux_menu_item(&self.app, id);
            } else {
                rejected.push(id);
            }
        }
        rejected
    }

    #[zbus(name = "AboutToShow")]
    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    #[zbus(name = "AboutToShowGroup")]
    fn about_to_show_group(&self, ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        let errors = ids
            .into_iter()
            .filter(|id| !linux_menu_item_exists(*id))
            .collect();
        (Vec::new(), errors)
    }

    #[zbus(property)]
    fn version(&self) -> u32 {
        4
    }

    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }
}

#[cfg(target_os = "linux")]
fn linux_menu_item_exists(id: i32) -> bool {
    id == 0 || LINUX_MENU_ITEM_IDS.contains(&id)
}

#[cfg(target_os = "linux")]
fn linux_menu_string(value: &str) -> zbus::zvariant::OwnedValue {
    zbus::zvariant::Value::from(value.to_string())
        .try_into()
        .expect("a string should convert to an owned D-Bus value")
}

#[cfg(target_os = "linux")]
fn linux_menu_properties(id: i32, names: &[String]) -> Option<LinuxMenuProperties> {
    let mut properties = LinuxMenuProperties::new();
    match id {
        0 => {
            properties.insert("children-display".to_string(), linux_menu_string("submenu"));
        }
        1..=4 => {
            let label = match id {
                1 => "Show",
                2 => "Collapse to bubble",
                3 => "Reload main window",
                4 => "Quit",
                _ => unreachable!(),
            };
            properties.insert("label".to_string(), linux_menu_string(label));
            properties.insert("enabled".to_string(), true.into());
            properties.insert("visible".to_string(), true.into());
        }
        _ => return None,
    }

    if !names.is_empty() {
        properties.retain(|name, _| names.iter().any(|requested| requested == name));
    }
    Some(properties)
}

#[cfg(target_os = "linux")]
fn linux_menu_layout(id: i32, property_names: &[String]) -> Option<LinuxMenuLayout> {
    let properties = linux_menu_properties(id, property_names)?;
    let children = if id == 0 {
        LINUX_MENU_ITEM_IDS
            .into_iter()
            .filter_map(|child_id| linux_menu_layout(child_id, property_names))
            .map(|LinuxMenuLayout(id, properties, children)| {
                zbus::zvariant::OwnedValue::try_from(zbus::zvariant::Structure::from((
                    id, properties, children,
                )))
                .expect("a menu layout should convert to an owned D-Bus value")
            })
            .collect()
    } else {
        Vec::<zbus::zvariant::OwnedValue>::new()
    };
    Some(LinuxMenuLayout(id, properties, children))
}

#[cfg(target_os = "linux")]
fn activate_linux_menu_item<R: Runtime>(app: &AppHandle<R>, id: i32) {
    match id {
        1 => request_show_main_window(app),
        2 => show_bubble_window(app),
        3 => reload_main_window(app),
        4 => request_linux_app_exit(app),
        _ => {}
    }
}

#[cfg(target_os = "linux")]
fn request_linux_app_exit<R: Runtime>(app: &AppHandle<R>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // Let the D-Bus menu event return before its connection is dropped,
        // then shut GTK/Tauri down from the main thread.
        tokio::time::sleep(Duration::from_millis(50)).await;
        let exit_app = app.clone();
        if let Err(error) = app.run_on_main_thread(move || exit_app.exit(0)) {
            tracing::warn!("failed to request application exit: {error}");
        }
    });
}

#[cfg(target_os = "linux")]
fn setup_linux_status_notifier<R: Runtime>(app: &AppHandle<R>) -> Result<(), String> {
    const ITEM_PATH: &str = "/StatusNotifierItem";
    const WATCHER_SERVICE: &str = "org.kde.StatusNotifierWatcher";
    const WATCHER_PATH: &str = "/StatusNotifierWatcher";
    const WATCHER_INTERFACE: &str = "org.kde.StatusNotifierWatcher";

    let service_name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
    let item = LinuxStatusNotifier {
        app: app.clone(),
        icon_pixmaps: linux_status_notifier_icon_pixmaps()?,
    };
    let menu = LinuxStatusNotifierMenu { app: app.clone() };
    let connection = zbus::blocking::connection::Builder::session()
        .map_err(|error| error.to_string())?
        .name(service_name.as_str())
        .map_err(|error| error.to_string())?
        .serve_at(ITEM_PATH, item)
        .map_err(|error| error.to_string())?
        .serve_at(LINUX_MENU_PATH, menu)
        .map_err(|error| error.to_string())?
        .build()
        .map_err(|error| error.to_string())?;

    connection
        .call_method(
            Some(WATCHER_SERVICE),
            WATCHER_PATH,
            Some(WATCHER_INTERFACE),
            "RegisterStatusNotifierItem",
            &(service_name.as_str(),),
        )
        .map_err(|error| error.to_string())?;
    app.manage(LinuxStatusNotifierConnection {
        _connection: connection,
    });
    Ok(())
}

#[cfg(target_os = "linux")]
fn linux_status_notifier_icon_pixmaps() -> Result<Vec<LinuxIconPixmap>, String> {
    let image = image::load_from_memory(include_bytes!("../icons/32x32.png"))
        .map_err(|error| error.to_string())?
        .into_rgba8();
    let (width, height) = image.dimensions();
    let mut argb = Vec::with_capacity(image.len());
    for pixel in image.as_raw().chunks_exact(4) {
        argb.extend_from_slice(&[pixel[3], pixel[0], pixel[1], pixel[2]]);
    }
    Ok(vec![(width as i32, height as i32, argb)])
}

fn setup_main_window_close<R: Runtime>(app: &AppHandle<R>, close_to_tray: bool) {
    if let Some(main) = app.get_webview_window(MAIN_WINDOW) {
        let app = app.clone();
        main.on_window_event(move |event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if close_to_tray {
                    api.prevent_close();
                    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
                        save_main_window_state(&window, "main");
                        let _ = window.hide();
                    }
                } else {
                    api.prevent_close();
                    show_bubble_window(&app);
                }
            }
        });
    }
}

#[cfg(target_os = "linux")]
fn prepare_linux_bubble_window<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    linux_bubble::prepare(app)
}

#[cfg(not(target_os = "linux"))]
fn prepare_linux_bubble_window<R: Runtime>(_app: &AppHandle<R>) -> tauri::Result<()> {
    Ok(())
}

fn hide_bubble_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(bubble) = app.get_webview_window(BUBBLE_WINDOW) {
        save_bubble_position(&bubble);
        let _ = bubble.hide();
    }
}

fn show_bubble_window<R: Runtime>(app: &AppHandle<R>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = bubble_window::enter(&app, None).await {
            tracing::error!("failed to enter bubble mode: {error}");
        }
    });
}

fn enforce_always_on_top<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    for label in [MAIN_WINDOW, BUBBLE_WINDOW] {
        if let Some(window) = app.get_webview_window(label) {
            window.set_always_on_top(true)?;
        }
    }
    Ok(())
}

fn save_main_window_state<R: Runtime>(window: &WebviewWindow<R>, mode: &str) {
    let maximized = window.is_maximized().ok();
    let main = if maximized == Some(false) {
        window_bounds::capture(window).ok()
    } else {
        None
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
    if window.is_visible().ok() != Some(true) {
        return;
    }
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

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_tray_menu_matches_the_native_tray_menu() {
        let expected = [
            (1, "Show"),
            (2, "Collapse to bubble"),
            (3, "Reload main window"),
            (4, "Quit"),
        ];

        assert_eq!(LINUX_MENU_ITEM_IDS, expected.map(|(id, _)| id));
        for (id, label) in expected {
            let mut properties = linux_menu_properties(id, &[]).unwrap();
            let actual = String::try_from(properties.remove("label").unwrap()).unwrap();
            assert_eq!(actual, label);
        }
        assert!(linux_menu_layout(0, &[]).is_some());
    }
}
