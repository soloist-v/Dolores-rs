#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod config_editor;
mod services;
mod settings;

use crate::config_editor::{config_list, config_set_list};
use crate::services::{
    DesktopSettings, DesktopWindowSettings, add_model_to_database, add_provider_to_database,
    configured_data_home, configured_log_dir_sync, configured_stop_hotkey_sync,
    configured_window_size_sync, default_log_dir, delete_mcp_server_from_database,
    delete_model_from_database, delete_provider_from_database, delete_session_from_database,
    desktop_config_path_to_absolute, desktop_path_to_config_string, desktop_stop_hotkey,
    list_mcp_server_rows, list_model_rows, list_provider_rows, load_data_home_config_yaml,
    load_desktop_settings, save_data_home_config_yaml, save_desktop_settings,
    save_desktop_window_state_sync, save_mcp_server_to_database,
};
use crate::settings::{
    McpServerDraft, McpServerRow, ModelDraft, ModelRow, ProviderDraft, ProviderRow,
    SettingsPanelKind, SettingsSaveRequest,
};
use dioxus::prelude::*;
use dioxus_desktop::{
    Config, LogicalSize, WindowBuilder,
    tao::{
        dpi::{LogicalPosition, PhysicalPosition, PhysicalSize},
        event::{Event, WindowEvent},
        window::{Icon, Window},
    },
};
use dolores_core::agent::AgentRunStatus;
use dolores_core::input::{
    audio_media_type, document_media_type, file_path_to_url, image_media_type, infer_mime_type,
    is_audio_mime, is_image_mime, is_video_mime, user_content_text_from_value, video_media_type,
};
use dolores_core::model::{ModelModalities, ModelModality};
use dolores_core::runtime::{AgentRuntime, AgentRuntimeOptions, RuntimeHandle};
use dolores_core::storage::{ChatItemRecord, RunLog, ToolCallRecord};
use dolores_core::storage::{DataHome, SessionStatus, default_data_home};
use pulldown_cmark::{Options, Parser, html};
use rfd::FileDialog;
use rig_core::OneOrMany;
use rig_core::message::{DocumentSourceKind, MimeType, UserContent};
use serde::Deserialize;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

static LOG_GUARD: OnceLock<tracing_appender::non_blocking::WorkerGuard> = OnceLock::new();
static GLOBAL_STOP_HOTKEY: OnceLock<Arc<AtomicBool>> = OnceLock::new();
const APP_CSS: &str = include_str!("../assets/app.css");
const DESKTOP_ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");

#[derive(Clone, PartialEq)]
struct SessionRow {
    id: String,
    title: String,
    status: String,
    current_model_id: String,
    workspace_kind: String,
    workspace_path: String,
}

#[derive(Clone, PartialEq)]
struct AttachmentDraft {
    source: AttachmentSource,
    label: String,
    kind: AttachmentKind,
}

#[derive(Clone, PartialEq)]
enum AttachmentSource {
    Path(PathBuf),
    Bytes { bytes: Vec<u8>, mime: &'static str },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AttachmentKind {
    Image,
    Audio,
    Video,
    File,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UiTheme {
    Light,
    Dark,
}

impl UiTheme {
    fn attr(self) -> &'static str {
        match self {
            UiTheme::Light => "light",
            UiTheme::Dark => "dark",
        }
    }

    fn next(self) -> Self {
        match self {
            UiTheme::Light => UiTheme::Dark,
            UiTheme::Dark => UiTheme::Light,
        }
    }

    fn icon(self) -> &'static str {
        match self {
            UiTheme::Light => "moon",
            UiTheme::Dark => "sun",
        }
    }

    fn title(self) -> &'static str {
        match self {
            UiTheme::Light => "Switch to dark theme",
            UiTheme::Dark => "Switch to light theme",
        }
    }
}

fn main() {
    init_logging();
    let window_state = configured_window_size_sync();
    let mut last_window_size_save = Instant::now()
        .checked_sub(Duration::from_secs(2))
        .unwrap_or_else(Instant::now);
    let mut latest_window_state = window_state;
    let mut restore_bounds_guard_until = None::<Instant>;
    let desktop_window = Rc::new(RefCell::new(None::<Arc<Window>>));
    let desktop_window_for_init = desktop_window.clone();
    let desktop_window_for_events = desktop_window.clone();
    let mut window_builder = WindowBuilder::new()
        .with_title("Dolores")
        .with_inner_size(LogicalSize::new(
            window_state.width as f64,
            window_state.height as f64,
        ))
        .with_min_inner_size(LogicalSize::new(900.0, 620.0));
    if let (Some(x), Some(y)) = (window_state.x, window_state.y) {
        window_builder = window_builder.with_position(LogicalPosition::new(x as f64, y as f64));
    }
    dioxus::LaunchBuilder::desktop()
        .with_cfg(
            Config::new()
                .with_window(window_builder)
                .with_icon(dolores_window_icon())
                .with_menu(None)
                .with_on_window(move |window, _| {
                    if window_state.maximized {
                        window.set_maximized(true);
                    }
                    desktop_window_for_init.replace(Some(window));
                })
                .with_custom_event_handler(move |event, _| {
                    if let Event::WindowEvent { event, .. } = event {
                        match event {
                            WindowEvent::Resized(size) => {
                                let window = desktop_window_for_events.borrow().clone();
                                let maximized =
                                    window_is_maximized_or_screen_sized(window.as_deref(), *size);
                                if latest_window_state.maximized && !maximized {
                                    restore_bounds_guard_until =
                                        Instant::now().checked_add(Duration::from_millis(800));
                                }
                                latest_window_state = if maximized {
                                    restore_bounds_guard_until = None;
                                    window_state_with_maximized(latest_window_state, true)
                                } else if restore_bounds_guard_until
                                    .is_some_and(|until| Instant::now() < until)
                                {
                                    window_state_with_maximized(latest_window_state, false)
                                } else {
                                    restore_bounds_guard_until = None;
                                    current_logical_window_state(
                                        latest_window_state,
                                        window.as_deref(),
                                        *size,
                                        None,
                                    )
                                    .unwrap_or_else(|| {
                                        if window.as_deref().is_some_and(Window::is_maximized) {
                                            window_state_with_maximized(latest_window_state, true)
                                        } else {
                                            window_state_with_size(
                                                latest_window_state,
                                                logical_window_size(window.as_deref(), *size),
                                            )
                                        }
                                    })
                                };
                                if last_window_size_save.elapsed() >= Duration::from_millis(700) {
                                    last_window_size_save = Instant::now();
                                    if let Err(exc) =
                                        save_desktop_window_state_sync(latest_window_state)
                                    {
                                        tracing::warn!("failed to save window state: {exc:#}");
                                    }
                                }
                            }
                            WindowEvent::Moved(position) => {
                                let window = desktop_window_for_events.borrow().clone();
                                let physical_size = window
                                    .as_deref()
                                    .map(Window::inner_size)
                                    .unwrap_or_else(|| {
                                        PhysicalSize::new(
                                            latest_window_state.width,
                                            latest_window_state.height,
                                        )
                                    });
                                let maximized = window_is_maximized_or_screen_sized(
                                    window.as_deref(),
                                    physical_size,
                                );
                                if latest_window_state.maximized && !maximized {
                                    restore_bounds_guard_until =
                                        Instant::now().checked_add(Duration::from_millis(800));
                                }
                                latest_window_state = if maximized {
                                    restore_bounds_guard_until = None;
                                    window_state_with_maximized(latest_window_state, true)
                                } else if restore_bounds_guard_until
                                    .is_some_and(|until| Instant::now() < until)
                                {
                                    window_state_with_maximized(latest_window_state, false)
                                } else {
                                    restore_bounds_guard_until = None;
                                    current_logical_window_state(
                                        latest_window_state,
                                        window.as_deref(),
                                        physical_size,
                                        Some(*position),
                                    )
                                    .unwrap_or_else(|| {
                                        if window.as_deref().is_some_and(Window::is_maximized) {
                                            window_state_with_maximized(latest_window_state, true)
                                        } else {
                                            window_state_with_position(
                                                latest_window_state,
                                                logical_window_position(
                                                    window.as_deref(),
                                                    *position,
                                                ),
                                            )
                                        }
                                    })
                                };
                            }
                            WindowEvent::CloseRequested => {
                                let window = desktop_window_for_events.borrow().clone();
                                let state = window
                                    .as_deref()
                                    .and_then(|window| {
                                        if restore_bounds_guard_until
                                            .is_some_and(|until| Instant::now() < until)
                                            && !window_is_maximized_or_screen_sized(
                                                Some(window),
                                                window.inner_size(),
                                            )
                                        {
                                            return Some(window_state_with_maximized(
                                                latest_window_state,
                                                false,
                                            ));
                                        }
                                        current_logical_window_state(
                                            latest_window_state,
                                            Some(window),
                                            window.inner_size(),
                                            None,
                                        )
                                    })
                                    .unwrap_or(latest_window_state);
                                if let Err(exc) = save_desktop_window_state_sync(state) {
                                    tracing::warn!("failed to save window state on close: {exc:#}");
                                }
                            }
                            _ => {}
                        }
                    }
                }),
        )
        .launch(App);
}

fn init_logging() {
    let log_dir = configured_log_dir_sync()
        .or_else(|_| default_log_dir())
        .unwrap_or_else(|_| PathBuf::from("logs"));
    let _ = std::fs::create_dir_all(&log_dir);
    let file_appender = tracing_appender::rolling::daily(&log_dir, "dolores-desktop.log");
    let (file_writer, guard) = tracing_appender::non_blocking(file_appender);
    let _ = LOG_GUARD.set(guard);
    let filter = std::env::var("DOLORES_LOG").unwrap_or_else(|_| "info".to_string());
    let filter = tracing_subscriber::EnvFilter::try_new(filter)
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let terminal_layer = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_target(false)
        .compact();
    let file_layer = tracing_subscriber::fmt::layer()
        .with_writer(file_writer)
        .with_ansi(false)
        .with_target(true);
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(terminal_layer)
        .with(file_layer)
        .try_init();
    tracing::info!("desktop logging initialized; log_dir={}", log_dir.display());
}

fn dolores_window_icon() -> Icon {
    let decoder = png::Decoder::new(Cursor::new(DESKTOP_ICON_PNG));
    let mut reader = decoder
        .read_info()
        .expect("desktop icon PNG should be readable");
    let mut buffer = vec![
        0;
        reader
            .output_buffer_size()
            .expect("desktop icon PNG output buffer should be bounded")
    ];
    let info = reader
        .next_frame(&mut buffer)
        .expect("desktop icon PNG should decode");
    let bytes = &buffer[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => bytes.to_vec(),
        png::ColorType::Rgb => {
            let mut rgba = Vec::with_capacity((info.width * info.height * 4) as usize);
            for pixel in bytes.chunks_exact(3) {
                rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
            }
            rgba
        }
        other => panic!("desktop icon PNG must be RGB or RGBA, got {other:?}"),
    };
    Icon::from_rgba(rgba, info.width, info.height).expect("desktop icon should be valid")
}

fn logical_window_size(window: Option<&Window>, physical_size: PhysicalSize<u32>) -> (u32, u32) {
    let Some(window) = window else {
        return (physical_size.width, physical_size.height);
    };
    let logical = physical_size.to_logical::<f64>(window.scale_factor());
    (
        logical.width.round().max(1.0) as u32,
        logical.height.round().max(1.0) as u32,
    )
}

fn logical_window_position(
    window: Option<&Window>,
    physical_position: PhysicalPosition<i32>,
) -> (i32, i32) {
    let Some(window) = window else {
        return (physical_position.x, physical_position.y);
    };
    let logical = physical_position.to_logical::<f64>(window.scale_factor());
    (logical.x.round() as i32, logical.y.round() as i32)
}

fn window_is_maximized_or_screen_sized(
    window: Option<&Window>,
    physical_size: PhysicalSize<u32>,
) -> bool {
    let Some(window) = window else {
        return false;
    };
    if window.is_maximized() {
        return true;
    }
    let Some(monitor) = window.current_monitor() else {
        return false;
    };
    let monitor_size = monitor.size();
    physical_size.width.saturating_add(16) >= monitor_size.width
        && physical_size.height.saturating_mul(100) >= monitor_size.height.saturating_mul(85)
}

fn current_logical_window_state(
    previous: DesktopWindowSettings,
    window: Option<&Window>,
    physical_size: PhysicalSize<u32>,
    physical_position: Option<PhysicalPosition<i32>>,
) -> Option<DesktopWindowSettings> {
    let window = window?;
    if let Some(state) = native_window_placement_state(window, previous) {
        return Some(state);
    }
    if window_is_maximized_or_screen_sized(Some(window), physical_size) {
        return Some(window_state_with_maximized(previous, true));
    }
    let (width, height) = logical_window_size(Some(window), physical_size);
    let (x, y) = if let Some(position) = physical_position {
        logical_window_position(Some(window), position)
    } else {
        logical_window_position(Some(window), window.outer_position().ok()?)
    };
    Some(DesktopWindowSettings {
        width,
        height,
        x: Some(x),
        y: Some(y),
        maximized: window.is_maximized(),
    })
}

#[cfg(windows)]
fn native_window_placement_state(
    window: &Window,
    previous: DesktopWindowSettings,
) -> Option<DesktopWindowSettings> {
    use dioxus_desktop::tao::platform::windows::WindowExtWindows;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowPlacement, SW_SHOWMAXIMIZED, WINDOWPLACEMENT,
    };

    let hwnd = HWND(window.hwnd() as *mut core::ffi::c_void);
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    unsafe { GetWindowPlacement(hwnd, &mut placement) }.ok()?;
    let rect = placement.rcNormalPosition;
    let scale = window.scale_factor();
    let width = ((rect.right - rect.left) as f64 / scale).round().max(1.0) as u32;
    let height = ((rect.bottom - rect.top) as f64 / scale).round().max(1.0) as u32;
    if width == 0 || height == 0 {
        return Some(window_state_with_maximized(
            previous,
            placement.showCmd == SW_SHOWMAXIMIZED.0 as u32,
        ));
    }
    Some(DesktopWindowSettings {
        width,
        height,
        x: Some((rect.left as f64 / scale).round() as i32),
        y: Some((rect.top as f64 / scale).round() as i32),
        maximized: placement.showCmd == SW_SHOWMAXIMIZED.0 as u32,
    })
}

#[cfg(not(windows))]
fn native_window_placement_state(
    _window: &Window,
    _previous: DesktopWindowSettings,
) -> Option<DesktopWindowSettings> {
    None
}

fn window_state_with_size(
    mut state: DesktopWindowSettings,
    size: (u32, u32),
) -> DesktopWindowSettings {
    state.width = size.0;
    state.height = size.1;
    state.maximized = false;
    state
}

fn window_state_with_position(
    mut state: DesktopWindowSettings,
    position: (i32, i32),
) -> DesktopWindowSettings {
    state.x = Some(position.0);
    state.y = Some(position.1);
    state.maximized = false;
    state
}

fn window_state_with_maximized(
    mut state: DesktopWindowSettings,
    maximized: bool,
) -> DesktopWindowSettings {
    state.maximized = maximized;
    state
}

fn global_stop_hotkey_flag() -> Arc<AtomicBool> {
    GLOBAL_STOP_HOTKEY
        .get_or_init(|| {
            let flag = Arc::new(AtomicBool::new(false));
            install_global_stop_hotkey(flag.clone(), configured_stop_hotkey_sync());
            flag
        })
        .clone()
}

#[cfg(windows)]
fn install_global_stop_hotkey(flag: Arc<AtomicBool>, hotkey: String) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, RegisterHotKey, VK_ESCAPE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, WM_HOTKEY};

    std::thread::spawn(move || unsafe {
        const HOTKEY_ID: i32 = 0x444f;
        let label = hotkey.trim().to_string();
        let mut registered_label = label.clone();
        let (modifiers, key) = parse_global_stop_hotkey(&label).unwrap_or_else(|| {
            tracing::warn!("invalid global stop hotkey {}; using Ctrl+Alt+Esc", label);
            registered_label = "Ctrl+Alt+Esc".to_string();
            (MOD_CONTROL | MOD_ALT, VK_ESCAPE.0 as u32)
        });
        if RegisterHotKey(None, HOTKEY_ID, modifiers, key).is_err() {
            tracing::warn!("failed to register global stop hotkey {}", registered_label);
            return;
        }
        tracing::info!("registered global stop hotkey {}", registered_label);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_HOTKEY && msg.wParam.0 == HOTKEY_ID as usize {
                flag.store(true, Ordering::Release);
            }
        }
    });

    fn parse_global_stop_hotkey(value: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
        let mut modifiers = HOT_KEY_MODIFIERS(0);
        let mut key = None;
        for part in value.split('+') {
            let token = part.trim().to_ascii_lowercase();
            if token.is_empty() {
                return None;
            }
            match token.as_str() {
                "ctrl" | "control" => modifiers |= MOD_CONTROL,
                "alt" => modifiers |= MOD_ALT,
                "shift" => modifiers |= MOD_SHIFT,
                "win" | "windows" | "super" | "meta" => modifiers |= MOD_WIN,
                _ => {
                    if key.is_some() {
                        return None;
                    }
                    key = hotkey_key_code(&token);
                }
            }
        }
        let key = key?;
        (modifiers.0 != 0).then_some((modifiers, key))
    }

    fn hotkey_key_code(token: &str) -> Option<u32> {
        match token {
            "esc" | "escape" => Some(VK_ESCAPE.0 as u32),
            "backspace" => Some(0x08),
            "tab" => Some(0x09),
            "enter" | "return" => Some(0x0D),
            "space" => Some(0x20),
            "pageup" | "page_up" => Some(0x21),
            "pagedown" | "page_down" => Some(0x22),
            "end" => Some(0x23),
            "home" => Some(0x24),
            "left" => Some(0x25),
            "up" => Some(0x26),
            "right" => Some(0x27),
            "down" => Some(0x28),
            "insert" | "ins" => Some(0x2D),
            "delete" | "del" => Some(0x2E),
            _ if token.len() == 1 => {
                let ch = token.as_bytes()[0];
                if ch.is_ascii_alphanumeric() {
                    Some(ch.to_ascii_uppercase() as u32)
                } else {
                    None
                }
            }
            _ if token.len() >= 2 && token.starts_with('f') => token[1..]
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=24).contains(n))
                .map(|n| 0x70 + n - 1),
            _ => None,
        }
    }
}

#[cfg(not(windows))]
fn install_global_stop_hotkey(_flag: Arc<AtomicBool>, _hotkey: String) {}

#[component]
fn App() -> Element {
    let input = use_signal(String::new);
    let attachments = use_signal(Vec::<AttachmentDraft>::new);
    let mut status = use_signal(|| "Opening data home...".to_string());
    let home = use_signal(|| Option::<DataHome>::None);
    let runtime = use_signal(|| Option::<Arc<AgentRuntime>>::None);
    let handle = use_signal(|| Option::<RuntimeHandle>::None);
    let mut selected_session = use_signal(|| Option::<String>::None);
    let sessions = use_signal(Vec::<SessionRow>::new);
    let timeline = use_signal(Vec::<ChatItemRecord>::new);
    let mut settings_menu_open = use_signal(|| false);
    let mut settings_panel = use_signal(|| Option::<SettingsPanelKind>::None);
    let mut session_context_menu = use_signal(|| Option::<String>::None);
    let mut session_search_open = use_signal(|| false);
    let mut session_search_query = use_signal(String::new);
    let mut delete_session_candidate = use_signal(|| Option::<SessionRow>::None);
    let mut reset_candidate = use_signal(|| Option::<ChatItemRecord>::None);
    let mut sidebar_collapsed = use_signal(|| false);
    let mut ui_theme = use_signal(|| UiTheme::Light);
    let mut data_home_input = use_signal(String::new);
    let mut log_dir_input = use_signal(String::new);
    let mut global_stop_hotkey_input = use_signal(String::new);
    let mut current_data_home = use_signal(String::new);
    let mut config_yaml_input = use_signal(String::new);
    let provider_rows = use_signal(Vec::<ProviderRow>::new);
    let mut selected_provider_id = use_signal(String::new);
    let mut expanded_provider_id = use_signal(String::new);
    let provider_name_input = use_signal(String::new);
    let provider_base_url_input = use_signal(String::new);
    let provider_key_input = use_signal(String::new);
    let model_rows = use_signal(Vec::<ModelRow>::new);
    let mut selected_model_id = use_signal(String::new);
    let current_model_id = use_signal(String::new);
    let mut model_provider_id = use_signal(String::new);
    let model_name_input = use_signal(String::new);
    let model_api_model_input = use_signal(String::new);
    let model_modalities = use_signal(ModelModalities::default);
    let model_max_retries_input = use_signal(|| "20".to_string());
    let model_max_context_tokens_input = use_signal(|| "128000".to_string());
    let model_max_completion_tokens_input = use_signal(|| "1024".to_string());
    let model_parallel_tool_calls = use_signal(|| true);
    let model_is_default = use_signal(|| false);
    let mcp_server_rows = use_signal(Vec::<McpServerRow>::new);
    let mut selected_mcp_server_id = use_signal(String::new);
    let mcp_name_input = use_signal(String::new);
    let mcp_enabled_input = use_signal(|| true);
    let mcp_transport_input = use_signal(|| "stdio".to_string());
    let mcp_command_input = use_signal(String::new);
    let mcp_args_input = use_signal(String::new);
    let mcp_cwd_input = use_signal(|| "${workspace}".to_string());
    let mcp_env_json_input = use_signal(|| "{}".to_string());
    let mcp_url_input = use_signal(String::new);
    let mcp_headers_json_input = use_signal(|| "{}".to_string());
    let mcp_auth_input = use_signal(String::new);
    let mcp_timeout_ms_input = use_signal(|| "120000".to_string());
    let mcp_connect_timeout_ms_input = use_signal(|| "10000".to_string());
    let mcp_tools_include_input = use_signal(String::new);
    let mcp_tools_exclude_input = use_signal(String::new);
    let is_running = use_signal(|| false);
    let stop_requested = use_signal(|| false);
    let timeline_follow = use_signal(|| true);
    let timeline_scroll_tick = use_signal(|| 0u64);
    let has_messages = !timeline().is_empty();
    let active_title = selected_session_title(&sessions(), selected_session());
    let visible_sessions = filtered_sessions(&sessions(), &session_search_query());
    let global_stop_hotkey = global_stop_hotkey_flag();

    use_future(move || {
        let global_stop_hotkey = global_stop_hotkey.clone();
        async move {
            loop {
                tokio::time::sleep(Duration::from_millis(150)).await;
                if global_stop_hotkey.swap(false, Ordering::AcqRel) {
                    request_stop(handle, status, stop_requested, global_stop_hotkey_input());
                }
            }
        }
    });

    use_future(move || async move {
        let desktop_settings = load_desktop_settings().await.unwrap_or_default();
        global_stop_hotkey_input.set(desktop_stop_hotkey(&desktop_settings));
        let path = configured_data_home()
            .await
            .unwrap_or_else(|_| default_data_home().unwrap_or_else(|_| PathBuf::from("data")));
        data_home_input.set(desktop_path_to_config_string(&path));
        current_data_home.set(desktop_path_to_config_string(&path));
        let log_dir = configured_log_dir_sync()
            .or_else(|_| default_log_dir())
            .unwrap_or_else(|_| PathBuf::from("logs"));
        log_dir_input.set(desktop_path_to_config_string(&log_dir));
        config_yaml_input.set(load_data_home_config_yaml(&path).await.unwrap_or_default());
        open_data_home(
            path,
            home,
            sessions,
            timeline,
            selected_session,
            provider_rows,
            model_rows,
            mcp_server_rows,
            status,
        )
        .await;
    });

    rsx! {
        document::Style {
            "{APP_CSS}"
        }
        div {
            class: "min-h-screen bg-[var(--app-bg)] text-[var(--app-text)] antialiased",
            "data-theme": ui_theme().attr(),
            div { class: if sidebar_collapsed() { "grid h-screen grid-cols-[4.5rem_minmax(0,1fr)] overflow-hidden" } else { "grid h-screen grid-cols-[18rem_minmax(0,1fr)] overflow-hidden" },
                aside { class: "relative z-50 flex h-screen min-w-0 flex-col overflow-visible border-r border-[var(--sidebar-line)] bg-[var(--sidebar-bg)]",
                    div { class: if sidebar_collapsed() { "flex flex-col items-center gap-2 px-2 pb-2 pt-4" } else { "flex items-center justify-between gap-3 px-5 pb-2 pt-4" },
                        if sidebar_collapsed() {
                            button {
                                class: "sidebar-icon-button",
                                title: "Expand sidebar",
                                onclick: move |_| sidebar_collapsed.set(false),
                                AppIcon { name: "menu" }
                            }
                            button {
                                class: "sidebar-icon-button",
                                title: ui_theme().title(),
                                onclick: move |_| ui_theme.set(ui_theme().next()),
                                AppIcon { name: ui_theme().icon() }
                            }
                        } else {
                            div { class: "flex w-full items-center justify-between",
                                button {
                                    class: "sidebar-icon-button",
                                    title: "Collapse sidebar",
                                    onclick: move |_| sidebar_collapsed.set(true),
                                    AppIcon { name: "menu" }
                                }
                                div { class: "flex items-center gap-2",
                                    button {
                                        class: "sidebar-icon-button",
                                        title: "Search",
                                        onclick: move |_| {
                                            let next = !session_search_open();
                                            session_search_open.set(next);
                                            if !next {
                                                session_search_query.set(String::new());
                                            }
                                        },
                                        AppIcon { name: "search" }
                                    }
                                    button {
                                        class: "sidebar-icon-button",
                                        title: ui_theme().title(),
                                        onclick: move |_| ui_theme.set(ui_theme().next()),
                                        AppIcon { name: ui_theme().icon() }
                                    }
                                }
                            }
                        }
                    }
                    div { class: if sidebar_collapsed() { "flex flex-col items-center gap-2 px-2 pb-2 pt-2" } else { "px-3 pb-2 pt-2" },
                        button {
                            class: if sidebar_collapsed() { "sidebar-icon-button" } else { "sidebar-action-button" },
                            title: "发起新对话",
                            onclick: {
                                move |_| start_new_chat(
                                    runtime,
                                    handle,
                                    selected_session,
                                    timeline,
                                    status,
                                )
                            },
                            AppIcon { name: "compose" }
                            if !sidebar_collapsed() {
                                span { "发起新对话" }
                            }
                        }
                        button {
                            class: if sidebar_collapsed() { "sidebar-icon-button" } else { "sidebar-action-button" },
                            title: "打开项目",
                            onclick: {
                                move |_| open_project_session(
                                    home,
                                    runtime,
                                    handle,
                                    selected_session,
                                    sessions,
                                    timeline,
                                    timeline_follow,
                                    status,
                                )
                            },
                            AppIcon { name: "folder" }
                            if !sidebar_collapsed() {
                                span { "打开项目" }
                            }
                        }
                    }
                    div { class: if sidebar_collapsed() { "min-h-0 flex-1 overflow-auto px-2 pb-3 pt-2" } else { "min-h-0 flex-1 overflow-auto px-3 pb-3 pt-2" },
                        if !sidebar_collapsed() {
                            div { class: "sidebar-section-header",
                                div { class: "sidebar-section-label", "对话" }
                                if !session_search_query().trim().is_empty() {
                                    div { class: "sidebar-section-count", "{visible_sessions.len()} / {sessions().len()}" }
                                }
                            }
                            if session_search_open() {
                                div { class: "sidebar-search",
                                    AppIcon { name: "search" }
                                    input {
                                        class: "sidebar-search-input",
                                        r#type: "search",
                                        placeholder: "搜索会话",
                                        value: "{session_search_query()}",
                                        autofocus: true,
                                        oninput: move |event| session_search_query.set(event.value()),
                                    }
                                    if !session_search_query().is_empty() {
                                        button {
                                            class: "sidebar-search-clear",
                                            title: "Clear search",
                                            onclick: move |_| session_search_query.set(String::new()),
                                            AppIcon { name: "x" }
                                        }
                                    }
                                }
                            }
                            if visible_sessions.is_empty() {
                                div { class: "sidebar-empty-state",
                                    if session_search_query().trim().is_empty() {
                                        "No conversations"
                                    } else {
                                        "No matching conversations"
                                    }
                                }
                            }
                            for session in visible_sessions.iter() {
                                div {
                                    key: "{session.id}",
                                    class: if selected_session().as_deref() == Some(session.id.as_str()) {
                                        "sidebar-session is-active"
                                    } else {
                                        "sidebar-session"
                                    },
                                    oncontextmenu: {
                                        let session_id = session.id.clone();
                                        move |event| {
                                            event.prevent_default();
                                            session_context_menu.set(Some(session_id.clone()));
                                        }
                                    },
                                    button {
                                        class: "sidebar-session-main",
                                        title: "{session.title}",
                                        onclick: {
                                            let id = session.id.clone();
                                            let session_model_id = session.current_model_id.clone();
                                            let mut selected_session = selected_session;
                                            let mut current_model_id = current_model_id;
                                            move |_| {
                                                session_context_menu.set(None);
                                                selected_session.set(Some(id.clone()));
                                                current_model_id.set(active_session_model_id(
                                                    &model_rows(),
                                                    &session_model_id,
                                                ));
                                                if let Some(runtime_handle) = handle()
                                                    && runtime_handle.session_id() == id
                                                {
                                                    let id = id.clone();
                                                    spawn(async move {
                                                        refresh_runtime_timeline(runtime_handle, id, timeline)
                                                            .await;
                                                    });
                                                } else if let Some(store) = home() {
                                                    let id = id.clone();
                                                    spawn(async move {
                                                        refresh_home_timeline(store, id, timeline).await;
                                                    });
                                                }
                                            }
                                        },
                                        div { class: "sidebar-row-icon",
                                            AppIcon { name: "chat" }
                                        }
                                        div { class: "min-w-0 flex-1",
                                            div { class: "truncate text-sm font-medium text-[var(--text)]", "{session.title}" }
                                            div { class: if is_session_running(session) { "sidebar-session-status is-running" } else { "sidebar-session-status" },
                                                if is_session_running(session) {
                                                    span { class: "sidebar-running-dot" }
                                                }
                                                span { "{session.status} · {session.workspace_kind}" }
                                            }
                                        }
                                    }
                                    if is_session_running(session) {
                                        button {
                                            class: "sidebar-session-stop",
                                            title: "停止会话",
                                            onclick: {
                                                let session_id = session.id.clone();
                                                move |_| stop_sidebar_session(
                                                    home,
                                                    runtime,
                                                    handle,
                                                    sessions,
                                                    timeline,
                                                    selected_session,
                                                    status,
                                                    is_running,
                                                    stop_requested,
                                                    session_id.clone(),
                                                )
                                            },
                                            AppIcon { name: "stop" }
                                        }
                                    }
                                    if session_context_menu().as_deref() == Some(session.id.as_str()) {
                                        div {
                                            class: "sidebar-context-backdrop",
                                            onclick: move |_| session_context_menu.set(None),
                                        }
                                        div { class: "sidebar-context-menu",
                                            button {
                                                class: "sidebar-context-menu-item",
                                                onclick: {
                                                    let session = session.clone();
                                                    move |_| {
                                                        session_context_menu.set(None);
                                                        open_session_workspace(session.clone(), status);
                                                    }
                                                },
                                                AppIcon { name: "folder" }
                                                span { "打开工作目录" }
                                            }
                                            button {
                                                class: "sidebar-context-menu-item",
                                                disabled: is_session_running(session),
                                                onclick: {
                                                    let session = session.clone();
                                                    move |_| {
                                                        session_context_menu.set(None);
                                                        restart_session_runtime(
                                                            home,
                                                            runtime,
                                                            handle,
                                                            selected_session,
                                                            sessions,
                                                            timeline,
                                                            timeline_follow,
                                                            status,
                                                            is_running,
                                                            stop_requested,
                                                            model_rows,
                                                            current_model_id,
                                                            session.clone(),
                                                        );
                                                    }
                                                },
                                                AppIcon { name: "reset" }
                                                span { "Restart session runtime" }
                                            }
                                            button {
                                                class: "sidebar-context-menu-item is-danger",
                                                onclick: {
                                                    let session = session.clone();
                                                    move |_| {
                                                        session_context_menu.set(None);
                                                        delete_session_candidate.set(Some(session.clone()));
                                                    }
                                                },
                                                AppIcon { name: "trash" }
                                                span { "删除会话" }
                                            }
                                        }
                                    }
                                }
                            }
                        } else {
                            for session in sessions().iter() {
                                button {
                                    key: "{session.id}",
                                    class: if selected_session().as_deref() == Some(session.id.as_str()) {
                                        "sidebar-session-collapsed is-active"
                                    } else {
                                        "sidebar-session-collapsed"
                                    },
                                    title: "{session.title}",
                                    onclick: {
                                        let id = session.id.clone();
                                        let session_model_id = session.current_model_id.clone();
                                        let mut selected_session = selected_session;
                                        let mut current_model_id = current_model_id;
                                        move |_| {
                                            selected_session.set(Some(id.clone()));
                                            current_model_id.set(active_session_model_id(
                                                &model_rows(),
                                                &session_model_id,
                                            ));
                                            if let Some(runtime_handle) = handle()
                                                && runtime_handle.session_id() == id
                                            {
                                                let id = id.clone();
                                                spawn(async move {
                                                    refresh_runtime_timeline(runtime_handle, id, timeline)
                                                        .await;
                                                });
                                            } else if let Some(store) = home() {
                                                let id = id.clone();
                                                spawn(async move {
                                                    refresh_home_timeline(store, id, timeline).await;
                                                });
                                            }
                                        }
                                    },
                                    div { class: "sidebar-monogram", "{session_monogram(&session.title)}" }
                                }
                            }
                        }
                    }
                    if !sidebar_collapsed() {
                        div { class: "px-3 pb-3",
                            div { class: "sidebar-subtle-status truncate", "{status()}" }
                        }
                    }
                    div { class: if sidebar_collapsed() { "settings-menu-host border-t border-[var(--sidebar-line)] px-2 pb-3 pt-2" } else { "settings-menu-host border-t border-[var(--sidebar-line)] px-3 pb-3 pt-3" },
                        button {
                            class: if sidebar_collapsed() {
                                "sidebar-footer-button-collapsed"
                            } else {
                                "sidebar-footer-button"
                            },
                            title: "Settings",
                            onclick: move |_| settings_menu_open.set(!settings_menu_open()),
                            if sidebar_collapsed() {
                                AppIcon { name: "settings" }
                            } else {
                                div { class: "sidebar-row-icon",
                                    AppIcon { name: "settings" }
                                }
                                div {
                                    div { class: "text-sm font-medium text-[var(--text)]", "设置和帮助" }
                                    div { class: "mt-1 text-xs text-[var(--text-muted)]", "Desktop preferences" }
                                }
                            }
                        }
                        if settings_menu_open() {
                            settings::SettingsMenu {
                                on_select: move |kind| settings_panel.set(Some(kind)),
                                on_close: move |_| settings_menu_open.set(false),
                            }
                        }
                    }
                }
                main { class: "relative flex h-screen min-w-0 flex-col bg-[var(--main-bg)]",
                    if has_messages {
                        div { class: "chat-header",
                            "{active_title}"
                        }
                    }
                    if has_messages {
                        Timeline {
                            timeline,
                            home: home(),
                            handle: handle(),
                            status,
                            follow: timeline_follow,
                            scroll_tick: timeline_scroll_tick,
                            on_reset: move |item: ChatItemRecord| reset_candidate.set(Some(item)),
                        }
                        div { class: "chat-composer-shell",
                            ChatComposer {
                                input,
                                attachments,
                                model_rows,
                                current_model_id,
                                timeline_follow,
                                timeline_scroll_tick,
                                is_running: is_running(),
                                stop_requested: stop_requested(),
                                on_model_select: move |model_id: String| select_runtime_model(
                                    home,
                                    handle,
                                    selected_session,
                                    status,
                                    current_model_id,
                                    model_rows,
                                    model_id,
                                ),
                                on_submit: move |text: String| {
                                    submit_input(
                                        home,
                                        runtime,
                                        handle,
                                        selected_session,
                                        sessions,
                                        timeline,
                                        status,
                                        is_running,
                                        stop_requested,
                                        current_model_id,
                                        model_rows,
                                        attachments,
                                        timeline_follow,
                                        text,
                                    );
                                },
                                on_stop: move |_| request_stop(
                                    handle,
                                    status,
                                    stop_requested,
                                    global_stop_hotkey_input(),
                                ),
                            }
                        }
                    } else {
                        div { class: "empty-chat-shell",
                            div { class: "empty-chat-inner",
                                CenterComposer {
                                    input,
                                    attachments,
                                    model_rows,
                                    current_model_id,
                                    timeline_follow,
                                    timeline_scroll_tick,
                                    is_running: is_running(),
                                    stop_requested: stop_requested(),
                                    on_model_select: move |model_id: String| select_runtime_model(
                                        home,
                                        handle,
                                        selected_session,
                                        status,
                                        current_model_id,
                                        model_rows,
                                        model_id,
                                    ),
                                    on_submit: move |text: String| {
                                        submit_input(
                                            home,
                                            runtime,
                                            handle,
                                            selected_session,
                                            sessions,
                                            timeline,
                                            status,
                                            is_running,
                                            stop_requested,
                                            current_model_id,
                                            model_rows,
                                            attachments,
                                            timeline_follow,
                                            text,
                                        );
                                    },
                                    on_stop: move |_| request_stop(
                                        handle,
                                        status,
                                        stop_requested,
                                        global_stop_hotkey_input(),
                                    ),
                                }
                            }
                        }
                    }
                }
            }
            if let Some(kind) = settings_panel() {
                settings::SettingsPanel {
                    kind,
                    data_home_input,
                    log_dir_input,
                    global_stop_hotkey_input,
                    config_yaml_input,
                    provider_rows,
                    selected_provider_id,
                    expanded_provider_id,
                    provider_name_input,
                    provider_base_url_input,
                    provider_key_input,
                    model_rows,
                    selected_model_id,
                    model_provider_id,
                    model_name_input,
                    model_api_model_input,
                    model_modalities,
                    model_max_retries_input,
                    model_max_context_tokens_input,
                    model_max_completion_tokens_input,
                    model_parallel_tool_calls,
                    model_is_default,
                    mcp_server_rows,
                    selected_mcp_server_id,
                    mcp_name_input,
                    mcp_enabled_input,
                    mcp_transport_input,
                    mcp_command_input,
                    mcp_args_input,
                    mcp_cwd_input,
                    mcp_env_json_input,
                    mcp_url_input,
                    mcp_headers_json_input,
                    mcp_auth_input,
                    mcp_timeout_ms_input,
                    mcp_connect_timeout_ms_input,
                    mcp_tools_include_input,
                    mcp_tools_exclude_input,
                    current_data_home: current_data_home(),
                    on_close: move |_| settings_panel.set(None),
                    on_refresh_providers: move |_| {
                        if let Some(store) = home() {
                            spawn(async move {
                                refresh_home_providers(store, provider_rows).await;
                            });
                        } else {
                            status.set("Data home is not ready".to_string());
                        }
                    },
                    on_refresh_models: move |_| {
                        if let Some(store) = home() {
                            spawn(async move {
                                refresh_home_models(store, model_rows).await;
                            });
                        } else {
                            status.set("Data home is not ready".to_string());
                        }
                    },
                    on_refresh_mcp_servers: move |_| {
                        if let Some(store) = home() {
                            spawn(async move {
                                refresh_home_mcp_servers(store, mcp_server_rows).await;
                            });
                        } else {
                            status.set("Data home is not ready".to_string());
                        }
                    },
                    on_add_provider: move |draft: ProviderDraft| {
                        let Some(store) = home() else {
                            status.set("Data home is not ready".to_string());
                            return;
                        };
                        spawn(async move {
                            match add_provider_to_database(store.clone(), draft).await {
                                Ok(provider_id) => {
                                    selected_provider_id.set(provider_id.clone());
                                    expanded_provider_id.set(provider_id.clone());
                                    model_provider_id.set(provider_id.clone());
                                    refresh_home_providers(store.clone(), provider_rows).await;
                                    refresh_home_models(store, model_rows).await;
                                    status.set(format!("Provider saved: {provider_id}"));
                                }
                                Err(exc) => {
                                    status.set(format!("Provider save failed: {exc:#}"));
                                }
                            }
                        });
                    },
                    on_add_model: move |draft: ModelDraft| {
                        let Some(store) = home() else {
                            status.set("Data home is not ready".to_string());
                            return;
                        };
                        spawn(async move {
                            match add_model_to_database(store.clone(), draft).await {
                                Ok(model_id) => {
                                    selected_model_id.set(model_id.clone());
                                    refresh_home_models(store, model_rows).await;
                                    status.set(format!("Model saved: {model_id}"));
                                }
                                Err(exc) => status.set(format!("Model save failed: {exc:#}")),
                            }
                        });
                    },
                    on_save_mcp_server: move |draft: McpServerDraft| {
                        let Some(store) = home() else {
                            status.set("Data home is not ready".to_string());
                            return;
                        };
                        spawn(async move {
                            let previous_name = draft.previous_name.clone();
                            let next_name = draft.name.trim().to_string();
                            let previous_active = config_list(&config_yaml_input(), &["mcp", "servers"])
                                .iter()
                                .any(|server| server == &previous_name);
                            match save_mcp_server_to_database(store.clone(), draft).await {
                                Ok(server_id) => {
                                    selected_mcp_server_id.set(server_id.clone());
                                    if previous_active && previous_name != next_name && !next_name.is_empty() {
                                        let without_old = config_toggle_mcp_server_local(
                                            &config_yaml_input(),
                                            &previous_name,
                                            false,
                                        );
                                        config_yaml_input.set(config_toggle_mcp_server_local(
                                            &without_old,
                                            &next_name,
                                            true,
                                        ));
                                    }
                                    refresh_home_mcp_servers(store, mcp_server_rows).await;
                                    status.set(format!("MCP server saved: {server_id}"));
                                }
                                Err(exc) => status.set(format!("MCP server save failed: {exc:#}")),
                            }
                        });
                    },
                    on_delete_mcp_server: move |server_id: String| {
                        let Some(store) = home() else {
                            status.set("Data home is not ready".to_string());
                            return;
                        };
                        spawn(async move {
                            match delete_mcp_server_from_database(store.clone(), &server_id).await {
                                Ok(()) => {
                                    if selected_mcp_server_id() == server_id {
                                        selected_mcp_server_id.set(String::new());
                                    }
                                    refresh_home_mcp_servers(store, mcp_server_rows).await;
                                    status.set("MCP server deleted".to_string());
                                }
                                Err(exc) => status.set(format!("MCP server delete failed: {exc:#}")),
                            }
                        });
                    },
                    on_delete_model: move |model_id: String| {
                        let Some(store) = home() else {
                            status.set("Data home is not ready".to_string());
                            return;
                        };
                        spawn(async move {
                            match delete_model_from_database(store.clone(), &model_id).await {
                                Ok(()) => {
                                    if selected_model_id() == model_id {
                                        selected_model_id.set(String::new());
                                    }
                                    refresh_home_models(store, model_rows).await;
                                    status.set("Model deleted".to_string());
                                }
                                Err(exc) => status.set(format!("Model delete failed: {exc:#}")),
                            }
                        });
                    },
                    on_delete_provider: move |provider_id: String| {
                        let Some(store) = home() else {
                            status.set("Data home is not ready".to_string());
                            return;
                        };
                        spawn(async move {
                            match delete_provider_from_database(store.clone(), &provider_id).await {
                                Ok(()) => {
                                    if selected_provider_id() == provider_id {
                                        selected_provider_id.set(String::new());
                                    }
                                    if expanded_provider_id() == provider_id {
                                        expanded_provider_id.set(String::new());
                                    }
                                    if model_provider_id() == provider_id {
                                        model_provider_id.set(String::new());
                                    }
                                    selected_model_id.set(String::new());
                                    refresh_home_providers(store.clone(), provider_rows).await;
                                    refresh_home_models(store, model_rows).await;
                                    status.set("Provider deleted".to_string());
                                }
                                Err(exc) => status.set(format!("Provider delete failed: {exc:#}")),
                            }
                        });
                    },
                    on_save: move |request: SettingsSaveRequest| {
                        let path = match desktop_config_path_to_absolute(&request.data_home) {
                            Ok(path) => path,
                            Err(exc) => {
                                status.set(format!("Data home path failed: {exc:#}"));
                                return;
                            }
                        };
                        if path.as_os_str().is_empty() {
                            status.set("Data home path is empty".to_string());
                            return;
                        }
                        let log_dir = match desktop_config_path_to_absolute(&request.log_dir) {
                            Ok(path) => path,
                            Err(exc) => {
                                status.set(format!("Log directory path failed: {exc:#}"));
                                return;
                            }
                        };
                        if log_dir.as_os_str().is_empty() {
                            status.set("Log directory path is empty".to_string());
                            return;
                        }
                        spawn(async move {
                            let existing_settings = load_desktop_settings().await.unwrap_or_default();
                            match save_desktop_settings(&DesktopSettings {
                                data_home: Some(desktop_path_to_config_string(&path)),
                                log_dir: Some(desktop_path_to_config_string(&log_dir)),
                                global_stop_hotkey: Some(
                                    request.global_stop_hotkey.trim().to_string(),
                                ),
                                vscode_path: existing_settings.vscode_path,
                                window: existing_settings.window,
                            })
                            .await
                            {
                                Ok(()) => {
                                    if let Err(exc) =
                                        save_data_home_config_yaml(&path, &request.config_yaml).await
                                    {
                                        status.set(format!("Config save failed: {exc:#}"));
                                        return;
                                    }
                                    data_home_input.set(desktop_path_to_config_string(&path));
                                    log_dir_input.set(desktop_path_to_config_string(&log_dir));
                                    global_stop_hotkey_input.set(request.global_stop_hotkey.trim().to_string());
                                    current_data_home.set(desktop_path_to_config_string(&path));
                                    config_yaml_input.set(request.config_yaml);
                                    selected_session.set(None);
                                    open_data_home(
                                        path,
                                        home,
                                        sessions,
                                        timeline,
                                        selected_session,
                                        provider_rows,
                                        model_rows,
                                        mcp_server_rows,
                                        status,
                                    )
                                    .await;
                                    status.set(
                                        "Settings saved. Restart Dolores to use the new log directory or global hotkey."
                                            .to_string(),
                                    );
                                    settings_panel.set(None);
                                }
                                Err(exc) => status.set(format!("Settings save failed: {exc:#}")),
                            }
                        });
                    },
                }
            }
            if let Some(session) = delete_session_candidate() {
                DeleteSessionDialog {
                    session: session.clone(),
                    on_cancel: move |_| delete_session_candidate.set(None),
                    on_confirm: move |delete_workspace| {
                        delete_session_candidate.set(None);
                        delete_sidebar_session(
                            home,
                            runtime,
                            handle,
                            sessions,
                            timeline,
                            selected_session,
                            status,
                            is_running,
                            stop_requested,
                            session.id.clone(),
                            delete_workspace,
                        );
                    },
                }
            }
            if let Some(item) = reset_candidate() {
                ResetSessionDialog {
                    item: item.clone(),
                    on_cancel: move |_| reset_candidate.set(None),
                    on_confirm: move |_| {
                        reset_candidate.set(None);
                        reset_session_from_user_message(
                            home,
                            handle,
                            selected_session,
                            sessions,
                            timeline,
                            input,
                            attachments,
                            status,
                            is_running,
                            item.clone(),
                        );
                    },
                }
            }
        }
    }
}

#[component]
fn ChatComposer(
    input: Signal<String>,
    attachments: Signal<Vec<AttachmentDraft>>,
    model_rows: Signal<Vec<ModelRow>>,
    current_model_id: Signal<String>,
    timeline_follow: Signal<bool>,
    timeline_scroll_tick: Signal<u64>,
    is_running: bool,
    stop_requested: bool,
    on_model_select: EventHandler<String>,
    on_submit: EventHandler<String>,
    on_stop: EventHandler<()>,
) -> Element {
    let mut attachment_menu_open = use_signal(|| false);
    let mut model_menu_open = use_signal(|| false);
    let mut is_composing = use_signal(|| false);
    let expanded_provider = use_signal(String::new);
    let button_title = if stop_requested {
        "Waiting for current turn to finish"
    } else if is_running {
        "Stop after current turn"
    } else {
        "Send"
    };
    rsx! {
        div { class: "chat-composer",
            textarea {
                class: "chat-composer-input",
                "data-dolores-composer-input": "true",
                initial_value: "{input()}",
                placeholder: "询问 Dolores",
                oninput: move |event| input.set(event.value()),
                oncompositionstart: move |_| is_composing.set(true),
                oncompositionend: move |_| is_composing.set(false),
                onpaste: move |_| paste_clipboard_image(attachments),
                onkeydown: move |event| {
                    if !is_running
                        && !is_composing()
                        && !event.is_composing()
                        && event.key() == Key::Enter
                        && !event.modifiers().shift()
                    {
                        event.prevent_default();
                        submit_composer_message(
                            input,
                            attachments,
                            timeline_follow,
                            timeline_scroll_tick,
                            &on_submit,
                        );
                    }
                },
            }
            div { class: "chat-composer-footer",
                div { class: "center-composer-tools",
                    div { class: "composer-menu-host",
                        button {
                            class: "center-composer-tool",
                            title: "Add attachment",
                            onclick: move |_| {
                                model_menu_open.set(false);
                                attachment_menu_open.set(!attachment_menu_open());
                            },
                            "+"
                        }
                        if attachment_menu_open() {
                            div {
                                class: "composer-menu-backdrop",
                                onclick: move |_| attachment_menu_open.set(false),
                            }
                            AttachmentMenu {
                                attachments,
                                on_close: move |_| attachment_menu_open.set(false),
                            }
                        }
                    }
                }
                div { class: "center-composer-actions",
                    div { class: "composer-menu-host",
                        button {
                            class: "center-composer-mode",
                            title: "Model",
                            onclick: move |_| model_menu_open.set(!model_menu_open()),
                            span { "{active_model_name(&model_rows(), &current_model_id())}" }
                            AppIcon { name: "chevron-down" }
                        }
                        if model_menu_open() {
                            div {
                                class: "composer-menu-backdrop",
                                onclick: move |_| model_menu_open.set(false),
                            }
                            ModelMenu {
                                model_rows,
                                current_model_id,
                                expanded_provider,
                                on_select: move |model_id: String| {
                                    on_model_select.call(model_id);
                                    model_menu_open.set(false);
                                },
                            }
                        }
                    }
                    button {
                        class: "chat-composer-mic",
                        title: "Voice",
                        AppIcon { name: "mic" }
                    }
                    button {
                        class: if stop_requested { "center-composer-send is-waiting" } else { "center-composer-send" },
                        disabled: stop_requested,
                        title: button_title,
                        onclick: move |_| {
                            if is_running {
                                on_stop.call(());
                            } else {
                                submit_composer_message(
                            input,
                            attachments,
                            timeline_follow,
                            timeline_scroll_tick,
                            &on_submit,
                        );
                            }
                        },
                        if stop_requested {
                            AppIcon { name: "spinner" }
                        } else if is_running {
                            AppIcon { name: "stop" }
                        } else {
                            AppIcon { name: "send" }
                        }
                    }
                }
            }
            AttachmentTray { attachments }
        }
    }
}

#[component]
fn CenterComposer(
    input: Signal<String>,
    attachments: Signal<Vec<AttachmentDraft>>,
    model_rows: Signal<Vec<ModelRow>>,
    current_model_id: Signal<String>,
    timeline_follow: Signal<bool>,
    timeline_scroll_tick: Signal<u64>,
    is_running: bool,
    stop_requested: bool,
    on_model_select: EventHandler<String>,
    on_submit: EventHandler<String>,
    on_stop: EventHandler<()>,
) -> Element {
    let mut attachment_menu_open = use_signal(|| false);
    let mut model_menu_open = use_signal(|| false);
    let mut is_composing = use_signal(|| false);
    let expanded_provider = use_signal(String::new);

    rsx! {
        div {
            div { class: "center-composer",
                textarea {
                class: "center-composer-input",
                "data-dolores-composer-input": "true",
                initial_value: "{input()}",
                placeholder: "需要我为你做些什么？",
                    oninput: move |event| input.set(event.value()),
                    oncompositionstart: move |_| is_composing.set(true),
                    oncompositionend: move |_| is_composing.set(false),
                    onpaste: move |_| paste_clipboard_image(attachments),
                    onkeydown: move |event| {
                        if !is_running
                            && !is_composing()
                            && !event.is_composing()
                            && event.key() == Key::Enter
                            && !event.modifiers().shift()
                        {
                            event.prevent_default();
                            submit_composer_message(
                            input,
                            attachments,
                            timeline_follow,
                            timeline_scroll_tick,
                            &on_submit,
                        );
                        }
                    },
                }
                div { class: "center-composer-footer",
                    div { class: "center-composer-tools",
                        div { class: "composer-menu-host",
                            button {
                                class: "center-composer-tool",
                                title: "Add attachment",
                                onclick: move |_| {
                                    model_menu_open.set(false);
                                    attachment_menu_open.set(!attachment_menu_open());
                                },
                                "+"
                            }
                            if attachment_menu_open() {
                                div {
                                    class: "composer-menu-backdrop",
                                    onclick: move |_| attachment_menu_open.set(false),
                                }
                                AttachmentMenu {
                                    attachments,
                                    on_close: move |_| attachment_menu_open.set(false),
                                }
                            }
                        }
                    }
                    div { class: "center-composer-actions",
                        div { class: "composer-menu-host",
                            button {
                                class: "center-composer-mode",
                                title: "Model",
                                onclick: move |_| model_menu_open.set(!model_menu_open()),
                                span { "{active_model_name(&model_rows(), &current_model_id())}" }
                                AppIcon { name: "chevron-down" }
                            }
                            if model_menu_open() {
                                div {
                                    class: "composer-menu-backdrop",
                                    onclick: move |_| model_menu_open.set(false),
                                }
                                ModelMenu {
                                    model_rows,
                                    current_model_id,
                                    expanded_provider,
                                    on_select: move |model_id: String| {
                                        on_model_select.call(model_id);
                                        model_menu_open.set(false);
                                    },
                                }
                            }
                        }
                        button {
                            class: if stop_requested { "center-composer-send is-waiting" } else { "center-composer-send" },
                            disabled: stop_requested,
                            title: if stop_requested { "Waiting for current turn to finish" } else if is_running { "Stop after current turn" } else { "Send" },
                            onclick: move |_| {
                                if is_running {
                                    on_stop.call(());
                                } else {
                                submit_composer_message(
                            input,
                            attachments,
                            timeline_follow,
                            timeline_scroll_tick,
                            &on_submit,
                        );
                                }
                            },
                            if stop_requested {
                                AppIcon { name: "spinner" }
                            } else if is_running {
                                AppIcon { name: "stop" }
                            } else {
                                AppIcon { name: "send" }
                            }
                        }
                    }
                }
                AttachmentTray { attachments }
            }
        }
    }
}

const SCROLL_TIMELINE_TO_BOTTOM_SCRIPT: &str = r#"
const el = document.getElementById("chat-timeline-scroll");
if (el) {
    el.dataset.programmaticScrollUntil = String(Date.now() + 600);
    const anchor = document.getElementById("chat-timeline-bottom-anchor");
    if (anchor) {
        anchor.scrollIntoView({ block: "end" });
    }
    el.scrollTop = el.scrollHeight;
    el.dataset.lastScrollTop = String(el.scrollTop);
    return true;
}
return false;
"#;

const TIMELINE_SCROLL_EDGE_SCRIPT: &str = r#"
const el = document.getElementById("chat-timeline-scroll");
if (!el) {
    return { edge: "", went_up: false };
}
const current = el.scrollTop;
const previous = Number(el.dataset.lastScrollTop ?? current);
const now = Date.now();
const programmaticUntil = Number(el.dataset.programmaticScrollUntil ?? 0);
const isProgrammatic = now < programmaticUntil;
const max = Math.max(0, el.scrollHeight - el.clientHeight);
const distanceFromBottom = Math.max(0, max - current);
const wentUp = !isProgrammatic && current < previous - 8 && distanceFromBottom > 24;
el.dataset.lastScrollTop = String(current);
el.dataset.lastEdgeScrollTop = String(current);
if (isProgrammatic) {
    return { edge: "", went_up: false };
}
if (current <= 4 && current < previous - 8) {
    return { edge: "top", went_up: wentUp };
}
if (max > 0 && current >= max - 4 && current > previous + 8) {
    return { edge: "bottom", went_up: wentUp };
}
return { edge: "", went_up: wentUp };
"#;

const TIMELINE_WHEEL_EDGE_SCRIPT: &str = r#"
const el = document.getElementById("chat-timeline-scroll");
if (!el) {
    return "";
}
const max = Math.max(0, el.scrollHeight - el.clientHeight);
const delta = Number(globalThis.__doloresTimelineWheelDelta ?? 0);
if (delta < 0 && el.scrollTop <= 4) {
    return "top";
}
if (delta > 0 && max > 0 && el.scrollTop >= max - 4) {
    return "bottom";
}
return "";
"#;

const TIMELINE_SCROLL_TO_TOP_SCRIPT: &str = r#"
const el = document.getElementById("chat-timeline-scroll");
if (el) {
    el.dataset.programmaticScrollUntil = String(Date.now() + 300);
    el.scrollTop = 0;
    el.dataset.lastScrollTop = String(el.scrollTop);
    el.dataset.lastEdgeScrollTop = String(el.scrollTop);
}
"#;

const TIMELINE_SCROLL_TO_BOTTOM_ONCE_SCRIPT: &str = r#"
const el = document.getElementById("chat-timeline-scroll");
if (el) {
    el.dataset.programmaticScrollUntil = String(Date.now() + 300);
    el.scrollTop = el.scrollHeight;
    el.dataset.lastScrollTop = String(el.scrollTop);
    el.dataset.lastEdgeScrollTop = String(el.scrollTop);
}
"#;

const TIMELINE_PAGE_SIZE: i64 = 100;

fn schedule_timeline_scroll_to_bottom() {
    let document = dioxus_document::document();
    spawn(async move {
        let _ = document
            .eval(SCROLL_TIMELINE_TO_BOTTOM_SCRIPT.to_string())
            .await;
        tokio::time::sleep(std::time::Duration::from_millis(32)).await;
        let _ = document
            .eval(SCROLL_TIMELINE_TO_BOTTOM_SCRIPT.to_string())
            .await;
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        let _ = document
            .eval(SCROLL_TIMELINE_TO_BOTTOM_SCRIPT.to_string())
            .await;
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TimelinePageDirection {
    Previous,
    Next,
}

#[derive(Clone)]
struct TimelinePageLoad {
    items: Vec<ChatItemRecord>,
    has_more: bool,
}

#[derive(Clone, PartialEq)]
struct ToolLogRef {
    session_id: String,
    session_db_path: String,
}

#[derive(Clone, PartialEq)]
struct SubAgentRunRef {
    child_id: String,
    session_db_path: String,
}

impl SubAgentRunRef {
    fn tool_log_ref(&self) -> ToolLogRef {
        ToolLogRef {
            session_id: self.child_id.clone(),
            session_db_path: self.session_db_path.clone(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
struct SubAgentToolResult {
    child_id: String,
    status: String,
    task: String,
    final_answer: String,
    session_db_path: String,
    conversation_path: String,
}

fn maybe_switch_timeline_page(
    timeline: Signal<Vec<ChatItemRecord>>,
    home: Option<DataHome>,
    handle: Option<RuntimeHandle>,
    mut status: Signal<String>,
    mut loading_page: Signal<bool>,
    mut no_previous: Signal<bool>,
    mut no_next: Signal<bool>,
    previous_page: Signal<Option<TimelinePageLoad>>,
    next_page: Signal<Option<TimelinePageLoad>>,
    direction: TimelinePageDirection,
) {
    if loading_page() {
        return;
    }
    let items = timeline();
    let Some(first_item) = items.first().cloned() else {
        no_previous.set(true);
        no_next.set(true);
        return;
    };
    let last_item = items.last().cloned().unwrap_or_else(|| first_item.clone());
    match direction {
        TimelinePageDirection::Previous if no_previous() || first_item.item_seq <= 1 => {
            no_previous.set(true);
            return;
        }
        TimelinePageDirection::Next if no_next() => return,
        _ => {}
    }

    let cached = match direction {
        TimelinePageDirection::Previous => previous_page(),
        TimelinePageDirection::Next => next_page(),
    };
    if let Some(page) = cached {
        apply_timeline_page(
            timeline,
            loading_page,
            no_previous,
            no_next,
            previous_page,
            next_page,
            direction,
            page,
        );
        return;
    }

    spawn(async move {
        if loading_page() {
            return;
        }
        loading_page.set(true);
        let session_id = first_item.session_id.clone();
        let result = load_timeline_page(
            home,
            handle,
            &session_id,
            &first_item,
            &last_item,
            direction,
        )
        .await;
        match result {
            Ok(page) => {
                if page.items.is_empty() {
                    match direction {
                        TimelinePageDirection::Previous => no_previous.set(true),
                        TimelinePageDirection::Next => no_next.set(true),
                    }
                } else {
                    apply_timeline_page(
                        timeline,
                        loading_page,
                        no_previous,
                        no_next,
                        previous_page,
                        next_page,
                        direction,
                        page,
                    );
                }
            }
            Err(exc) => status.set(format!("Load timeline page failed: {exc:#}")),
        }
        loading_page.set(false);
    });
}

fn apply_timeline_page(
    mut timeline: Signal<Vec<ChatItemRecord>>,
    mut loading_page: Signal<bool>,
    mut no_previous: Signal<bool>,
    mut no_next: Signal<bool>,
    mut previous_page: Signal<Option<TimelinePageLoad>>,
    mut next_page: Signal<Option<TimelinePageLoad>>,
    direction: TimelinePageDirection,
    page: TimelinePageLoad,
) {
    match direction {
        TimelinePageDirection::Previous => {
            no_previous.set(!page.has_more);
            no_next.set(false);
        }
        TimelinePageDirection::Next => {
            no_previous.set(false);
            no_next.set(!page.has_more);
        }
    }
    previous_page.set(None);
    next_page.set(None);
    loading_page.set(false);
    timeline.set(page.items);

    spawn(async move {
        tokio::time::sleep(Duration::from_millis(32)).await;
        let script = match direction {
            TimelinePageDirection::Previous => TIMELINE_SCROLL_TO_BOTTOM_ONCE_SCRIPT,
            TimelinePageDirection::Next => TIMELINE_SCROLL_TO_TOP_SCRIPT,
        };
        let _ = dioxus_document::document().eval(script.to_string()).await;
    });
}

fn prefetch_timeline_neighbors(
    timeline: Signal<Vec<ChatItemRecord>>,
    home: Option<DataHome>,
    handle: Option<RuntimeHandle>,
    mut previous_page: Signal<Option<TimelinePageLoad>>,
    mut next_page: Signal<Option<TimelinePageLoad>>,
    mut no_previous: Signal<bool>,
    mut no_next: Signal<bool>,
) {
    let items = timeline();
    let Some(first_item) = items.first().cloned() else {
        no_previous.set(true);
        no_next.set(true);
        previous_page.set(None);
        next_page.set(None);
        return;
    };
    let last_item = items.last().cloned().unwrap_or_else(|| first_item.clone());
    previous_page.set(None);
    next_page.set(None);
    no_previous.set(first_item.item_seq <= 1);
    no_next.set(true);
    let current_first_seq = first_item.item_seq;
    let current_last_seq = last_item.item_seq;
    let session_id = first_item.session_id.clone();

    if first_item.item_seq > 1 {
        let home = home.clone();
        let handle = handle.clone();
        let session_id = session_id.clone();
        let first_item = first_item.clone();
        let last_item = last_item.clone();
        spawn(async move {
            let Ok(page) = load_timeline_page(
                home,
                handle,
                &session_id,
                &first_item,
                &last_item,
                TimelinePageDirection::Previous,
            )
            .await
            else {
                return;
            };
            let current = timeline();
            if current.first().map(|item| item.item_seq) == Some(current_first_seq)
                && current.last().map(|item| item.item_seq) == Some(current_last_seq)
            {
                no_previous.set(page.items.is_empty());
                previous_page.set((!page.items.is_empty()).then_some(page));
            }
        });
    }

    spawn(async move {
        let Ok(page) = load_timeline_page(
            home,
            handle,
            &session_id,
            &first_item,
            &last_item,
            TimelinePageDirection::Next,
        )
        .await
        else {
            return;
        };
        let current = timeline();
        if current.first().map(|item| item.item_seq) == Some(current_first_seq)
            && current.last().map(|item| item.item_seq) == Some(current_last_seq)
        {
            no_next.set(page.items.is_empty());
            next_page.set((!page.items.is_empty()).then_some(page));
        }
    });
}

async fn load_timeline_page(
    home: Option<DataHome>,
    handle: Option<RuntimeHandle>,
    session_id: &str,
    first_item: &ChatItemRecord,
    last_item: &ChatItemRecord,
    direction: TimelinePageDirection,
) -> anyhow::Result<TimelinePageLoad> {
    let probe_limit = TIMELINE_PAGE_SIZE + 1;
    if let Some(runtime_handle) = handle
        && runtime_handle.session_id() == session_id
    {
        let rows = match direction {
            TimelinePageDirection::Previous => {
                runtime_handle
                    .load_chat_timeline_before(session_id, first_item.item_seq, probe_limit)
                    .await
            }
            TimelinePageDirection::Next => {
                runtime_handle
                    .load_chat_timeline(session_id, Some(last_item.item_seq), probe_limit)
                    .await
            }
        }?;
        return Ok(trim_timeline_page(rows, direction));
    }
    let Some(store) = home else {
        return Err(anyhow::anyhow!("No session store is available"));
    };
    let rows = match direction {
        TimelinePageDirection::Previous => {
            store
                .load_chat_timeline_before(session_id, first_item.item_seq, probe_limit)
                .await
        }
        TimelinePageDirection::Next => {
            store
                .load_chat_timeline(session_id, Some(last_item.item_seq), probe_limit)
                .await
        }
    }?;
    Ok(trim_timeline_page(rows, direction))
}

fn trim_timeline_page(
    mut rows: Vec<ChatItemRecord>,
    direction: TimelinePageDirection,
) -> TimelinePageLoad {
    let has_more = rows.len() > TIMELINE_PAGE_SIZE as usize;
    if has_more {
        match direction {
            TimelinePageDirection::Previous => {
                rows.remove(0);
            }
            TimelinePageDirection::Next => {
                rows.truncate(TIMELINE_PAGE_SIZE as usize);
            }
        }
    }
    TimelinePageLoad {
        items: rows,
        has_more,
    }
}

fn request_timeline_follow(
    mut timeline_follow: Signal<bool>,
    mut timeline_scroll_tick: Signal<u64>,
) {
    timeline_follow.set(true);
    timeline_scroll_tick.set(timeline_scroll_tick().wrapping_add(1));
    schedule_timeline_scroll_to_bottom();
}

fn request_timeline_follow_latest(
    mut timeline: Signal<Vec<ChatItemRecord>>,
    home: Option<DataHome>,
    handle: Option<RuntimeHandle>,
    mut status: Signal<String>,
    mut timeline_follow: Signal<bool>,
    mut timeline_scroll_tick: Signal<u64>,
) {
    timeline_follow.set(true);
    timeline_scroll_tick.set(timeline_scroll_tick().wrapping_add(1));
    let session_id = timeline()
        .first()
        .map(|item| item.session_id.clone())
        .or_else(|| {
            handle
                .as_ref()
                .map(|runtime_handle| runtime_handle.session_id().to_string())
        });
    let Some(session_id) = session_id else {
        schedule_timeline_scroll_to_bottom();
        return;
    };
    spawn(async move {
        let result = if let Some(runtime_handle) = handle
            && runtime_handle.session_id() == session_id
        {
            runtime_handle
                .load_chat_timeline(&session_id, None, TIMELINE_PAGE_SIZE)
                .await
        } else if let Some(store) = home {
            store
                .load_chat_timeline(&session_id, None, TIMELINE_PAGE_SIZE)
                .await
        } else {
            Err(anyhow::anyhow!("No session store is available"))
        };
        match result {
            Ok(items) => {
                timeline.set(items);
                schedule_timeline_scroll_to_bottom();
            }
            Err(exc) => status.set(format!("Load latest messages failed: {exc:#}")),
        }
    });
}

fn handle_timeline_wheel(
    delta_y: f64,
    timeline: Signal<Vec<ChatItemRecord>>,
    home: Option<DataHome>,
    handle: Option<RuntimeHandle>,
    status: Signal<String>,
    loading_page: Signal<bool>,
    no_previous: Signal<bool>,
    no_next: Signal<bool>,
    previous_page: Signal<Option<TimelinePageLoad>>,
    next_page: Signal<Option<TimelinePageLoad>>,
) {
    let document = dioxus_document::document();
    spawn(async move {
        let set_delta_script = format!(
            "globalThis.__doloresTimelineWheelDelta = {};",
            serde_json::to_string(&delta_y).unwrap_or_else(|_| "0".to_string())
        );
        let _ = document.eval(set_delta_script).await;
        let Ok(edge) = document.eval(TIMELINE_WHEEL_EDGE_SCRIPT.to_string()).await else {
            return;
        };
        match edge.as_str().unwrap_or_default() {
            "top" => maybe_switch_timeline_page(
                timeline,
                home,
                handle,
                status,
                loading_page,
                no_previous,
                no_next,
                previous_page,
                next_page,
                TimelinePageDirection::Previous,
            ),
            "bottom" => maybe_switch_timeline_page(
                timeline,
                home,
                handle,
                status,
                loading_page,
                no_previous,
                no_next,
                previous_page,
                next_page,
                TimelinePageDirection::Next,
            ),
            _ => {}
        }
    });
}

fn submit_composer_message(
    mut input: Signal<String>,
    mut attachments: Signal<Vec<AttachmentDraft>>,
    timeline_follow: Signal<bool>,
    timeline_scroll_tick: Signal<u64>,
    on_submit: &EventHandler<String>,
) {
    let text = input().trim().to_string();
    if text.is_empty() && attachments().is_empty() {
        return;
    }
    request_timeline_follow(timeline_follow, timeline_scroll_tick);
    on_submit.call(text);
    input.set(String::new());
    set_composer_input_dom(String::new());
    attachments.set(Vec::new());
}

fn set_composer_input_dom(value: String) {
    let script_value = serde_json::to_string(&value).unwrap_or_else(|_| "\"\"".to_string());
    let script = format!(
        r#"
const value = {script_value};
for (const el of document.querySelectorAll('[data-dolores-composer-input="true"]')) {{
    el.value = value;
    el.dispatchEvent(new Event('input', {{ bubbles: true }}));
    el.focus();
}}
return true;
"#
    );
    let document = dioxus_document::document();
    spawn(async move {
        let _ = document.eval(script).await;
    });
}

#[component]
fn AttachmentMenu(
    attachments: Signal<Vec<AttachmentDraft>>,
    on_close: EventHandler<()>,
) -> Element {
    rsx! {
        div { class: "composer-popover attachment-menu",
            button {
                class: "composer-popover-item",
                onclick: move |_| {
                    add_image_attachment(attachments);
                    on_close.call(());
                },
                AppIcon { name: "image" }
                span { "添加图片" }
            }
            button {
                class: "composer-popover-item",
                onclick: move |_| {
                    add_file_attachment(attachments);
                    on_close.call(());
                },
                AppIcon { name: "file" }
                span { "添加文件" }
            }
        }
    }
}

#[component]
fn ModelMenu(
    model_rows: Signal<Vec<ModelRow>>,
    current_model_id: Signal<String>,
    expanded_provider: Signal<String>,
    on_select: EventHandler<String>,
) -> Element {
    let rows = model_rows();
    let active_id = active_model_id(&rows, &current_model_id());
    let providers = provider_groups(&rows);
    let visible_provider_id = if expanded_provider().trim().is_empty() {
        providers
            .first()
            .map(|(provider_id, _, _)| provider_id.clone())
            .unwrap_or_default()
    } else {
        expanded_provider()
    };
    let visible_models = providers
        .iter()
        .find(|(provider_id, _, _)| provider_id == &visible_provider_id)
        .map(|(_, _, models)| models.clone())
        .unwrap_or_default();
    rsx! {
        div { class: "composer-popover model-menu",
            if providers.is_empty() {
                div { class: "composer-popover-empty", "No models configured" }
            }
            if !providers.is_empty() {
                div { class: "model-menu-providers",
                    for (provider_id, provider_label, _) in providers {
                        button {
                            class: if visible_provider_id == provider_id {
                                "model-menu-provider-button is-active"
                            } else {
                                "model-menu-provider-button"
                            },
                            onmouseenter: {
                                let provider_id = provider_id.clone();
                                move |_| expanded_provider.set(provider_id.clone())
                            },
                            onclick: {
                                let provider_id = provider_id.clone();
                                move |_| {
                                    expanded_provider.set(provider_id.clone());
                                }
                            },
                            span { "{provider_label}" }
                            AppIcon { name: "chevron-down" }
                        }
                    }
                }
                div { class: "model-menu-models",
                    for model in visible_models {
                        button {
                            class: if active_id.as_deref() == Some(model.id.as_str()) {
                                "model-menu-model is-active"
                            } else {
                                "model-menu-model"
                            },
                            onclick: {
                                let model_id = model.id.clone();
                                move |_| on_select.call(model_id.clone())
                            },
                            span { class: "truncate", "{model.name}" }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn AttachmentTray(attachments: Signal<Vec<AttachmentDraft>>) -> Element {
    let items = attachments();
    if items.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "attachment-tray",
            for (idx, item) in items.iter().enumerate() {
                div { class: "attachment-pill",
                    if item.kind == AttachmentKind::Image {
                        AppIcon { name: "image" }
                    } else {
                        AppIcon { name: "file" }
                    }
                    span { "{item.label}" }
                    button {
                        title: "Remove attachment",
                        onclick: move |_| {
                            let mut next = attachments();
                            if idx < next.len() {
                                next.remove(idx);
                            }
                            attachments.set(next);
                        },
                        "×"
                    }
                }
            }
        }
    }
}

fn add_image_attachment(attachments: Signal<Vec<AttachmentDraft>>) {
    let Some(paths) = FileDialog::new()
        .add_filter("Images", &["png", "jpg", "jpeg", "gif", "webp", "svg"])
        .pick_files()
    else {
        return;
    };
    append_path_attachments(attachments, paths, Some(AttachmentKind::Image));
}

fn add_file_attachment(attachments: Signal<Vec<AttachmentDraft>>) {
    let Some(paths) = FileDialog::new().pick_files() else {
        return;
    };
    append_path_attachments(attachments, paths, None);
}

fn append_path_attachments(
    mut attachments: Signal<Vec<AttachmentDraft>>,
    paths: Vec<PathBuf>,
    forced_kind: Option<AttachmentKind>,
) {
    let mut next = attachments();
    for path in paths {
        let label = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("attachment")
            .to_string();
        let mime = infer_mime_type(&path);
        let kind = forced_kind.unwrap_or_else(|| {
            if is_image_mime(mime) {
                AttachmentKind::Image
            } else if is_audio_mime(mime) {
                AttachmentKind::Audio
            } else if is_video_mime(mime) {
                AttachmentKind::Video
            } else {
                AttachmentKind::File
            }
        });
        next.push(AttachmentDraft {
            source: AttachmentSource::Path(path),
            label,
            kind,
        });
    }
    attachments.set(next);
}

fn paste_clipboard_image(mut attachments: Signal<Vec<AttachmentDraft>>) {
    spawn(async move {
        let Ok(bytes) = tokio::task::spawn_blocking(read_clipboard_png).await else {
            return;
        };
        let Ok(bytes) = bytes else {
            return;
        };
        let mut next = attachments();
        next.push(AttachmentDraft {
            source: AttachmentSource::Bytes {
                bytes,
                mime: "image/png",
            },
            label: "pasted-image.png".to_string(),
            kind: AttachmentKind::Image,
        });
        attachments.set(next);
    });
}

fn build_agent_input(
    text: String,
    attachments: &[AttachmentDraft],
) -> std::result::Result<OneOrMany<UserContent>, String> {
    let mut parts = Vec::new();
    let text = text.trim().to_string();
    if !text.is_empty() {
        parts.push(UserContent::text(text));
    }
    for attachment in attachments {
        match &attachment.source {
            AttachmentSource::Path(path) => {
                let mime = infer_mime_type(path);
                let url = file_path_to_url(path);
                match attachment.kind {
                    AttachmentKind::Image => {
                        parts.push(UserContent::image_url(
                            url,
                            image_media_type(mime),
                            Some(Default::default()),
                        ));
                    }
                    AttachmentKind::Audio => {
                        parts.push(UserContent::audio_url(url, audio_media_type(mime)));
                    }
                    AttachmentKind::Video => {
                        parts.push(UserContent::Video(rig_core::message::Video {
                            data: DocumentSourceKind::Url(url),
                            media_type: video_media_type(mime),
                            additional_params: None,
                        }));
                    }
                    AttachmentKind::File => {
                        parts.push(UserContent::document_url(url, document_media_type(mime)));
                    }
                }
            }
            AttachmentSource::Bytes { bytes, mime } => match attachment.kind {
                AttachmentKind::Image => {
                    parts.push(UserContent::image_raw(
                        bytes.clone(),
                        image_media_type(mime),
                        Some(Default::default()),
                    ));
                }
                AttachmentKind::Audio => {
                    parts.push(UserContent::audio_raw(
                        bytes.clone(),
                        audio_media_type(mime),
                    ));
                }
                AttachmentKind::Video => {
                    parts.push(UserContent::Video(rig_core::message::Video {
                        data: DocumentSourceKind::Raw(bytes.clone()),
                        media_type: video_media_type(mime),
                        additional_params: None,
                    }));
                }
                AttachmentKind::File => {
                    parts.push(UserContent::document_raw(
                        bytes.clone(),
                        document_media_type(mime),
                    ));
                }
            },
        }
    }
    OneOrMany::many(parts).map_err(|exc| exc.to_string())
}

fn read_clipboard_png() -> anyhow::Result<Vec<u8>> {
    let mut clipboard = arboard::Clipboard::new()?;
    let image = clipboard.get_image()?;
    let mut png_bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(
            &mut png_bytes,
            image.width.try_into()?,
            image.height.try_into()?,
        );
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&image.bytes)?;
    }
    Ok(png_bytes)
}

fn copy_text_to_clipboard(text: String, mut status: Signal<String>, mut copied: Signal<bool>) {
    spawn(async move {
        let result = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
            let mut clipboard = arboard::Clipboard::new()?;
            clipboard.set_text(text)?;
            Ok(())
        })
        .await;
        match result {
            Ok(Ok(())) => {
                copied.set(true);
                status.set("Copied summary".to_string());
                tokio::time::sleep(Duration::from_secs(2)).await;
                copied.set(false);
            }
            Ok(Err(exc)) => status.set(format!("Copy failed: {exc:#}")),
            Err(exc) => status.set(format!("Copy failed: {exc:#}")),
        }
    });
}

fn active_model_id(rows: &[ModelRow], current_model_id: &str) -> Option<String> {
    let current = current_model_id.trim();
    if !current.is_empty() && rows.iter().any(|model| model.id == current) {
        return Some(current.to_string());
    }
    rows.iter()
        .find(|model| model.is_default)
        .or_else(|| rows.first())
        .map(|model| model.id.clone())
}

fn active_session_model_id(rows: &[ModelRow], session_model_id: &str) -> String {
    active_model_id(rows, session_model_id).unwrap_or_default()
}

fn config_toggle_mcp_server_local(config: &str, name: &str, active: bool) -> String {
    let name = name.trim();
    if name.is_empty() {
        return config.to_string();
    }
    let mut servers = config_list(config, &["mcp", "servers"]);
    servers.retain(|server| server.trim() != name);
    if active {
        servers.push(name.to_string());
    }
    config_set_list(config, &["mcp", "servers"], servers)
}

fn active_model_name(rows: &[ModelRow], current_model_id: &str) -> String {
    active_model_id(rows, current_model_id)
        .and_then(|id| rows.iter().find(|model| model.id == id).cloned())
        .map(|model| model.name)
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "选择模型".to_string())
}

fn attachments_include_image(attachments: &[AttachmentDraft]) -> bool {
    attachments
        .iter()
        .any(|attachment| attachment.kind == AttachmentKind::Image)
}

fn active_model_supports_image_input(rows: &[ModelRow], current_model_id: &str) -> bool {
    active_model_id(rows, current_model_id)
        .and_then(|id| rows.iter().find(|model| model.id == id).cloned())
        .map(|model| model.modalities.input.contains(&ModelModality::Image))
        .unwrap_or(false)
}

fn provider_groups(rows: &[ModelRow]) -> Vec<(String, String, Vec<ModelRow>)> {
    let mut grouped = BTreeMap::<String, Vec<ModelRow>>::new();
    for model in rows {
        grouped
            .entry(model.provider_id.clone())
            .or_default()
            .push(model.clone());
    }
    grouped
        .into_iter()
        .map(|(provider_id, mut models)| {
            models.sort_by(|a, b| a.name.cmp(&b.name).then(a.api_model.cmp(&b.api_model)));
            let label = models
                .first()
                .map(|model| model.provider_name.clone())
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| provider_id.clone());
            (provider_id, label, models)
        })
        .collect()
}

#[component]
fn AppIcon(name: &'static str) -> Element {
    let path = match name {
        "menu" => "M4 6h16M4 12h16M4 18h16",
        "search" => "M15.5 15.5L20 20M17 10.5a6.5 6.5 0 11-13 0a6.5 6.5 0 0113 0z",
        "x" => "M6 6l12 12M18 6L6 18",
        "compose" => "M4 17.5V20h2.5L17.8 8.7l-2.5-2.5L4 17.5zM13.9 5.1l2.5 2.5",
        "chevron-down" => "M7 10l5 5l5-5",
        "arrow-down" => "M12 5v14M6 13l6 6l6-6",
        "send" => "M7 5v14l12-7L7 5z",
        "stop" => "M8 8h8v8H8z",
        "spinner" => "M12 3a9 9 0 109 9",
        "moon" => "M20.5 14.5A8.5 8.5 0 1110 3.5a7 7 0 0010.5 11z",
        "sun" => {
            "M12 4V2M12 22v-2M4 12H2M22 12h-2M5.6 5.6L4.2 4.2M19.8 19.8l-1.4-1.4M18.4 5.6l1.4-1.4M4.2 19.8l1.4-1.4M12 8a4 4 0 100 8a4 4 0 000-8z"
        }
        "folder" => "M3.5 6.5h6l2 2h9v9a2 2 0 01-2 2h-15a2 2 0 01-2-2v-9a2 2 0 012-2z",
        "chat" => "M5 6.5h14a1 1 0 011 1v8a1 1 0 01-1 1H9l-4 3v-3H5a1 1 0 01-1-1v-8a1 1 0 011-1z",
        "trash" => "M5 7h14M10 11v6M14 11v6M8 7l1-3h6l1 3M7 7l1 14h8l1-14",
        "reset" => "M4 7v5h5M5.5 12a7 7 0 111.9 4.8",
        "copy" => "M8 8h10v12H8V8zm-3 8H4V4h10v1",
        "check" => "M5 12.5l4 4L19 7",
        "tools" => "M4 7h10M4 17h10M18 7h2M18 17h2M15 5v4M15 15v4M7 10v4M4 12h6",
        "mic" => {
            "M12 4a2.5 2.5 0 00-2.5 2.5V12a2.5 2.5 0 005 0V6.5A2.5 2.5 0 0012 4zM6.5 11.5a5.5 5.5 0 0011 0M12 17v3M9 20h6"
        }
        "sparkle" => "M12 3l1.8 5.2L19 10l-5.2 1.8L12 17l-1.8-5.2L5 10l5.2-1.8L12 3z",
        "settings" => {
            "M12 3.5l1 2.2l2.4.5l-1.7 1.7l.4 2.4L12 9.2l-2.1 1.1l.4-2.4L8.6 6.2l2.4-.5L12 3.5zm0 6.6a1.9 1.9 0 100 3.8a1.9 1.9 0 000-3.8zM4.6 13.1l2.1.4l.8 1.9l-1.4 1.7l1.6 1.6l1.7-1.4l1.9.8l.4 2.1h2.3l.4-2.1l1.9-.8l1.7 1.4l1.6-1.6l-1.4-1.7l.8-1.9l2.1-.4v-2.3l-2.1-.4l-.8-1.9l1.4-1.7l-1.6-1.6l-1.7 1.4l-1.9-.8l-.4-2.1h-2.3l-.4 2.1l-1.9.8L7.8 5.2L6.2 6.8l1.4 1.7l-.8 1.9l-2.1.4v2.3z"
        }
        "image" => "M4 5h16v14H4V5zm3 10l3.5-4l2.5 3l2-2.5l3 3.5M8.5 8.5h.01",
        "file" => "M7 3h7l4 4v14H7V3zm7 0v5h5",
        _ => "M12 12h.01",
    };
    let fill = if matches!(name, "send" | "stop") {
        "currentColor"
    } else {
        "none"
    };
    let stroke = if matches!(name, "send" | "stop") {
        "none"
    } else {
        "currentColor"
    };
    let class = if name == "spinner" {
        "h-5 w-5 composer-spinner"
    } else {
        "h-5 w-5"
    };

    rsx! {
        svg {
            class: class,
            view_box: "0 0 24 24",
            fill: "{fill}",
            stroke: "{stroke}",
            stroke_width: "1.8",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            path { d: "{path}" }
        }
    }
}

#[component]
fn Timeline(
    timeline: Signal<Vec<ChatItemRecord>>,
    home: Option<DataHome>,
    handle: Option<RuntimeHandle>,
    status: Signal<String>,
    mut follow: Signal<bool>,
    scroll_tick: Signal<u64>,
    on_reset: EventHandler<ChatItemRecord>,
) -> Element {
    let items = timeline();
    let mut loading_page = use_signal(|| false);
    let no_previous = use_signal(|| false);
    let no_next = use_signal(|| true);
    let previous_page = use_signal(|| Option::<TimelinePageLoad>::None);
    let next_page = use_signal(|| Option::<TimelinePageLoad>::None);
    let first_seq = items.first().map(|item| item.item_seq).unwrap_or(1);
    let last_seq = items.last().map(|item| item.item_seq).unwrap_or(0);
    let session_id = items
        .first()
        .map(|item| item.session_id.clone())
        .unwrap_or_default();
    let prefetch_home = home.clone();
    let prefetch_handle = handle.clone();
    use_effect(use_reactive(
        (&session_id, &first_seq, &last_seq),
        move |_| {
            loading_page.set(false);
            prefetch_timeline_neighbors(
                timeline,
                prefetch_home.clone(),
                prefetch_handle.clone(),
                previous_page,
                next_page,
                no_previous,
                no_next,
            );
        },
    ));
    let show_previous_page = !items.is_empty() && (!no_previous() || previous_page().is_some());
    let show_next_page = !items.is_empty() && (!no_next() || next_page().is_some());
    let current_page_label = timeline_page_label(&items);
    let previous_page_label = previous_page()
        .as_ref()
        .map(|page| format!("Previous page · {}", timeline_page_label(&page.items)))
        .unwrap_or_else(|| "Previous page".to_string());
    let next_page_label = next_page()
        .as_ref()
        .map(|page| format!("Next page · {}", timeline_page_label(&page.items)))
        .unwrap_or_else(|| "Next page".to_string());
    let active_reasoning_id = items.iter().enumerate().rev().find_map(|(index, item)| {
        if item.kind != "reasoning" {
            return None;
        }
        let is_last_item = index + 1 == items.len();
        is_last_item.then_some(item.id)
    });
    let scroll_revision = timeline_scroll_revision(&items);
    use_effect(use_reactive((&scroll_revision,), move |_| {
        let _ = scroll_tick();
        if !follow() {
            return;
        }
        schedule_timeline_scroll_to_bottom();
    }));

    rsx! {
        div { class: "chat-timeline-shell",
            div {
                id: "chat-timeline-scroll",
                class: "chat-timeline",
                onmounted: move |_| {
                    if follow() {
                        schedule_timeline_scroll_to_bottom();
                    }
                },
                onscroll: {
                    move |_| {
                        spawn(async move {
                            let document = dioxus_document::document();
                            let Ok(scroll_state) =
                                document.eval(TIMELINE_SCROLL_EDGE_SCRIPT.to_string()).await
                            else {
                                return;
                            };
                            if scroll_state
                                .get("went_up")
                                .and_then(serde_json::Value::as_bool)
                                .unwrap_or(false)
                            {
                                follow.set(false);
                            }
                        });
                    }
                },
                onwheel: {
                    let home = home.clone();
                    let handle = handle.clone();
                    move |event| {
                        handle_timeline_wheel(
                            event.delta().strip_units().y,
                            timeline,
                            home.clone(),
                            handle.clone(),
                            status,
                            loading_page,
                            no_previous,
                            no_next,
                            previous_page,
                            next_page,
                        );
                    }
                },
                div { class: "chat-timeline-inner",
                    if show_previous_page {
                        button {
                            class: "mx-auto mb-3 flex items-center gap-2 rounded border border-[var(--border)] px-3 py-1.5 text-xs text-[var(--text-muted)] hover:bg-[var(--surface-hover)]",
                            disabled: loading_page(),
                            onclick: {
                                let home = home.clone();
                                let handle = handle.clone();
                                move |_| maybe_switch_timeline_page(
                                    timeline,
                                    home.clone(),
                                    handle.clone(),
                                    status,
                                    loading_page,
                                    no_previous,
                                    no_next,
                                    previous_page,
                                    next_page,
                                    TimelinePageDirection::Previous,
                                )
                            },
                            if loading_page() {
                                "Loading page..."
                            } else {
                                "{previous_page_label}"
                            }
                        }
                    }
                    if !items.is_empty() {
                        div {
                            class: "mx-auto mb-4 w-fit rounded border border-[var(--border)] bg-[var(--surface)] px-3 py-1 text-[11px] text-[var(--text-faint)]",
                            "{current_page_label}"
                        }
                    }
                    for item in items {
                        ChatItemView {
                            item: item.clone(),
                            expand_reasoning: active_reasoning_id == Some(item.id),
                            home: home.clone(),
                            handle: handle.clone(),
                            tool_log: None,
                            allow_reset: true,
                            status,
                            follow,
                            on_reset: on_reset,
                        }
                    }
                    if show_next_page {
                        button {
                            class: "mx-auto mt-3 flex items-center gap-2 rounded border border-[var(--border)] px-3 py-1.5 text-xs text-[var(--text-muted)] hover:bg-[var(--surface-hover)]",
                            disabled: loading_page(),
                            onclick: {
                                let home = home.clone();
                                let handle = handle.clone();
                                move |_| maybe_switch_timeline_page(
                                    timeline,
                                    home.clone(),
                                    handle.clone(),
                                    status,
                                    loading_page,
                                    no_previous,
                                    no_next,
                                    previous_page,
                                    next_page,
                                    TimelinePageDirection::Next,
                                )
                            },
                            if loading_page() {
                                "Loading page..."
                            } else {
                                "{next_page_label}"
                            }
                        }
                    }
                    div { id: "chat-timeline-bottom-anchor", class: "chat-timeline-bottom-anchor" }
                }
            }
            button {
                class: if follow() { "timeline-follow-button is-active" } else { "timeline-follow-button" },
                title: if follow() { "正在跟随最新消息" } else { "跟随最新消息" },
                onclick: {
                    let home = home.clone();
                    let handle = handle.clone();
                    move |_| request_timeline_follow_latest(
                        timeline,
                        home.clone(),
                        handle.clone(),
                        status,
                        follow,
                        scroll_tick,
                    )
                },
                AppIcon { name: "arrow-down" }
            }
        }
    }
}

fn timeline_page_label(items: &[ChatItemRecord]) -> String {
    match (items.first(), items.last()) {
        (Some(first), Some(last)) if first.item_seq == last.item_seq => {
            format!("Message {}", first.item_seq)
        }
        (Some(first), Some(last)) => format!("Messages {}-{}", first.item_seq, last.item_seq),
        _ => "No messages".to_string(),
    }
}

fn timeline_scroll_revision(items: &[ChatItemRecord]) -> String {
    items
        .iter()
        .map(|item| {
            format!(
                "{}:{}:{}:{}",
                item.id,
                item.kind,
                item.status,
                item.content.len()
            )
        })
        .collect::<Vec<_>>()
        .join("|")
}

#[derive(Clone, PartialEq)]
struct UserMessageImage {
    src: String,
    label: String,
}

fn user_message_images(item: &ChatItemRecord) -> Vec<UserMessageImage> {
    let Some(input) = item.metadata.get("input") else {
        return Vec::new();
    };
    let Ok(parts) = serde_json::from_value::<OneOrMany<UserContent>>(input.clone()) else {
        return Vec::new();
    };

    parts
        .iter()
        .enumerate()
        .filter_map(|(index, part)| match part {
            UserContent::Image(image) => {
                let mime = image
                    .media_type
                    .as_ref()
                    .map(MimeType::to_mime_type)
                    .unwrap_or("image/png");
                image_src_from_document_source(&image.data, mime).map(|src| UserMessageImage {
                    src,
                    label: format!("image {}", index + 1),
                })
            }
            _ => None,
        })
        .collect()
}

fn image_src_from_document_source(source: &DocumentSourceKind, mime: &str) -> Option<String> {
    match source {
        DocumentSourceKind::Base64(data) if data.starts_with("data:") => Some(data.clone()),
        DocumentSourceKind::Base64(data) => Some(format!("data:{mime};base64,{data}")),
        DocumentSourceKind::Url(url)
            if url.starts_with("data:")
                || url.starts_with("file:")
                || url.starts_with("http://")
                || url.starts_with("https://") =>
        {
            Some(url.clone())
        }
        _ => None,
    }
}

fn user_message_display_text(item: &ChatItemRecord) -> String {
    item.metadata
        .get("input")
        .and_then(user_content_text_from_value)
        .unwrap_or_else(|| item.content.clone())
}

fn is_synthetic_user_item(item: &ChatItemRecord) -> bool {
    item.role.as_deref() == Some("user")
        && item
            .metadata
            .get("synthetic")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
}

#[derive(Clone, PartialEq)]
struct UsageSummary {
    prompt_tokens: Option<i64>,
    completion_tokens: Option<i64>,
    used_context_tokens: Option<i64>,
    max_context_tokens: Option<i64>,
    remaining_context_tokens: Option<i64>,
    remaining_context_percent: Option<f64>,
    used_context_percent: Option<f64>,
    fill_percent: f64,
}

fn assistant_usage_summary(item: &ChatItemRecord) -> Option<UsageSummary> {
    if item.kind != "assistant" || item.role.as_deref() != Some("assistant") {
        return None;
    }
    let usage = item.metadata.get("usage");
    let prompt_tokens = usage_i64(usage, &item.metadata, "input_tokens", "").or_else(|| {
        usage_i64(
            usage,
            &item.metadata,
            "prompt_tokens",
            "usage_prompt_tokens",
        )
    });
    let completion_tokens = usage_i64(usage, &item.metadata, "output_tokens", "").or_else(|| {
        usage_i64(
            usage,
            &item.metadata,
            "completion_tokens",
            "usage_completion_tokens",
        )
    });
    let mut total_tokens = usage_i64(usage, &item.metadata, "total_tokens", "usage_total_tokens");
    if total_tokens.is_none() {
        total_tokens = match (prompt_tokens, completion_tokens) {
            (Some(prompt), Some(completion)) => Some(prompt.saturating_add(completion)),
            _ => None,
        };
    }
    let max_context_tokens = usage_i64(usage, &item.metadata, "max_context_tokens", "");
    let mut remaining_context_tokens =
        usage_i64(usage, &item.metadata, "remaining_context_tokens", "");
    if remaining_context_tokens.is_none() {
        remaining_context_tokens = match (max_context_tokens, total_tokens) {
            (Some(limit), Some(total)) => Some(limit.saturating_sub(total).max(0)),
            _ => None,
        };
    }
    remaining_context_tokens = remaining_context_tokens.map(|remaining| remaining.max(0));
    let mut remaining_context_percent =
        usage_f64(usage, &item.metadata, "remaining_context_percent", "");
    if remaining_context_percent.is_none() {
        remaining_context_percent = match (remaining_context_tokens, max_context_tokens) {
            (Some(remaining), Some(limit)) if limit > 0 => {
                Some(((remaining as f64 / limit as f64) * 100.0).max(0.0))
            }
            _ => None,
        };
    }
    let used_context_percent = match (total_tokens, max_context_tokens) {
        (Some(total), Some(limit)) if limit > 0 => {
            Some(((total as f64 / limit as f64) * 100.0).max(0.0))
        }
        _ => remaining_context_percent.map(|remaining| (100.0 - remaining).clamp(0.0, 100.0)),
    };
    if prompt_tokens.is_none()
        && completion_tokens.is_none()
        && total_tokens.is_none()
        && remaining_context_tokens.is_none()
    {
        return None;
    }
    let fill_percent = used_context_percent.unwrap_or(0.0).clamp(0.0, 100.0);
    Some(UsageSummary {
        prompt_tokens,
        completion_tokens,
        used_context_tokens: total_tokens,
        max_context_tokens,
        remaining_context_tokens,
        remaining_context_percent,
        used_context_percent,
        fill_percent,
    })
}

fn usage_i64(
    usage: Option<&serde_json::Value>,
    metadata: &serde_json::Value,
    nested_key: &str,
    legacy_key: &str,
) -> Option<i64> {
    usage
        .and_then(|value| value.get(nested_key))
        .and_then(serde_json::Value::as_i64)
        .or_else(|| {
            (!legacy_key.is_empty())
                .then(|| metadata.get(legacy_key).and_then(serde_json::Value::as_i64))
                .flatten()
        })
}

fn usage_f64(
    usage: Option<&serde_json::Value>,
    metadata: &serde_json::Value,
    nested_key: &str,
    legacy_key: &str,
) -> Option<f64> {
    usage
        .and_then(|value| value.get(nested_key))
        .and_then(serde_json::Value::as_f64)
        .or_else(|| {
            (!legacy_key.is_empty())
                .then(|| metadata.get(legacy_key).and_then(serde_json::Value::as_f64))
                .flatten()
        })
}

fn format_token_count(value: i64) -> String {
    let abs = value.abs();
    if abs >= 1_000_000 {
        format!("{:.1}M", value as f64 / 1_000_000.0)
    } else if abs >= 10_000 {
        format!("{:.1}k", value as f64 / 1_000.0)
    } else {
        value.to_string()
    }
}

fn usage_used_label(usage: &UsageSummary) -> String {
    match (usage.used_context_tokens, usage.max_context_tokens) {
        (Some(used), Some(limit)) => format!(
            "已用 {} / {}",
            format_token_count(used),
            format_token_count(limit)
        ),
        (Some(used), None) => format!("已用 {}", format_token_count(used)),
        _ => "Token usage".to_string(),
    }
}

fn usage_detail_label(usage: &UsageSummary) -> String {
    let mut parts = Vec::new();
    if let Some(prompt) = usage.prompt_tokens {
        parts.push(format!("输入 {}", format_token_count(prompt)));
    }
    if let Some(completion) = usage.completion_tokens {
        parts.push(format!("输出 {}", format_token_count(completion)));
    }
    if let Some(total) = usage.used_context_tokens {
        parts.push(format!("总计 {}", format_token_count(total)));
    }
    if let Some(percent) = usage.used_context_percent {
        parts.push(format!("已用 {:.1}%", percent.clamp(0.0, 100.0)));
    }
    if let Some(remaining) = usage.remaining_context_tokens {
        parts.push(format!("剩余 {}", format_token_count(remaining)));
    }
    if let Some(percent) = usage.remaining_context_percent {
        parts.push(format!("剩余 {:.1}%", percent.clamp(0.0, 100.0)));
    }
    parts.join(" · ")
}

#[component]
fn UsageView(usage: UsageSummary) -> Element {
    let used_label = usage_used_label(&usage);
    let detail_label = usage_detail_label(&usage);
    let fill = usage.fill_percent;
    rsx! {
        div { class: "chat-usage",
            div { class: "chat-usage-top",
                span { class: "chat-usage-title", "{used_label}" }
                if !detail_label.is_empty() {
                    span { class: "chat-usage-detail", "{detail_label}" }
                }
            }
            if usage.max_context_tokens.is_some() && usage.used_context_tokens.is_some() {
                div { class: "chat-usage-bar",
                    div {
                        class: "chat-usage-bar-fill",
                        style: "width: {fill}%;",
                    }
                }
            }
        }
    }
}

#[component]
fn ChatItemView(
    item: ChatItemRecord,
    expand_reasoning: bool,
    home: Option<DataHome>,
    handle: Option<RuntimeHandle>,
    tool_log: Option<ToolLogRef>,
    allow_reset: bool,
    status: Signal<String>,
    follow: Signal<bool>,
    on_reset: EventHandler<ChatItemRecord>,
) -> Element {
    let assistant_html = if item.kind != "reasoning"
        && item.kind != "tool"
        && item.role.as_deref() != Some("user")
    {
        markdown_to_html(&item.content)
    } else {
        String::new()
    };
    let class_name = match item.kind.as_str() {
        "reasoning" => "chat-item thinking",
        "tool" => "chat-item tool",
        _ if item.status == "error" => "chat-item assistant is-error",
        _ if item.role.as_deref() == Some("user") => "chat-item user",
        _ => "chat-item assistant",
    };
    let bubble_class = match item.kind.as_str() {
        "reasoning" => "chat-thinking-body",
        "tool" => "chat-tool-body",
        _ if item.status == "error" => "chat-assistant-body chat-error-body",
        _ if item.role.as_deref() == Some("user") => "chat-user-bubble",
        _ => "chat-assistant-body",
    };
    let user_images = if item.role.as_deref() == Some("user") {
        user_message_images(&item)
    } else {
        Vec::new()
    };
    let user_text = if item.role.as_deref() == Some("user") {
        user_message_display_text(&item)
    } else {
        String::new()
    };
    let usage = assistant_usage_summary(&item);
    let can_reset =
        allow_reset && item.role.as_deref() == Some("user") && !is_synthetic_user_item(&item);
    let can_copy_summary = item.kind == "assistant"
        && item.role.as_deref() == Some("assistant")
        && item.status != "error"
        && !item.content.trim().is_empty();
    let summary_copied = use_signal(|| false);
    rsx! {
        div { class: "{class_name}",
            match item.kind.as_str() {
                "reasoning" => rsx! {
                    details { open: expand_reasoning,
                        summary { class: "chat-thinking-summary",
                            span { class: "chat-thinking-icon", AppIcon { name: "sparkle" } }
                            span { "Thinking" }
                            span { class: "chat-thinking-chevron", AppIcon { name: "chevron-down" } }
                        }
                        div { class: "{bubble_class}", "{item.content}" }
                    }
                },
                "tool" => rsx! {
                    ToolCallView {
                        item: item.clone(),
                        home,
                        handle,
                        tool_log,
                    }
                },
                _ => rsx! {
                    if item.role.as_deref() == Some("user") {
                        div { class: "chat-user-row",
                            if can_reset {
                                button {
                                    class: "chat-reset-button",
                                    title: "从这里重新编辑",
                                    onclick: {
                                        let item = item.clone();
                                        move |_| on_reset.call(item.clone())
                                    },
                                    AppIcon { name: "reset" }
                                }
                            }
                            div { class: "{bubble_class}",
                                div { class: "chat-user-content",
                                    if !user_text.trim().is_empty() {
                                        div { class: "chat-user-text", "{user_text}" }
                                    }
                                    if !user_images.is_empty() {
                                        div { class: "chat-user-images",
                                            for image in user_images {
                                                img {
                                                    class: "chat-user-image",
                                                    src: "{image.src}",
                                                    alt: "{image.label}",
                                                    title: "{image.label}",
                                                    onload: move |_| {
                                                        if follow() {
                                                            schedule_timeline_scroll_to_bottom();
                                                        }
                                                    },
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        div { class: "chat-assistant-block",
                            div {
                                class: "{bubble_class} markdown-body",
                                dangerous_inner_html: "{assistant_html}",
                            }
                            if can_copy_summary {
                                button {
                                    class: if summary_copied() { "chat-copy-summary-button is-copied" } else { "chat-copy-summary-button" },
                                    title: if summary_copied() { "已复制" } else { "复制这段总结" },
                                    onclick: {
                                        let text = item.content.clone();
                                        move |_| copy_text_to_clipboard(text.clone(), status, summary_copied)
                                    },
                                    if summary_copied() {
                                        AppIcon { name: "check" }
                                    } else {
                                        AppIcon { name: "copy" }
                                    }
                                }
                            }
                            if let Some(usage) = usage {
                                UsageView { usage }
                            }
                        }
                    }
                },
            }
        }
    }
}

#[component]
fn ToolCallView(
    item: ChatItemRecord,
    home: Option<DataHome>,
    handle: Option<RuntimeHandle>,
    tool_log: Option<ToolLogRef>,
) -> Element {
    let mut details = use_signal(|| Option::<ToolCallRecord>::None);
    let mut loaded = use_signal(|| false);
    let mut error = use_signal(String::new);
    let mut subagent_run = use_signal(|| Option::<SubAgentRunRef>::None);
    let summary_label = tool_summary_label(&item.content);

    rsx! {
        if let Some(run) = subagent_run() {
            SubAgentRunDialog {
                run,
                on_close: move |_| subagent_run.set(None),
            }
        }
        details {
            summary {
                class: "chat-tool-summary",
                onclick: move |_| {
                    if loaded() {
                        return;
                    }
                    loaded.set(true);
                    let Some(tool_call_db_id) = item.tool_call_db_id else {
                        error.set("Tool detail id is missing".to_string());
                        return;
                    };
                    let session_id = item.session_id.clone();
                    let home = home.clone();
                    let handle = handle.clone();
                    let tool_log = tool_log.clone();
                    spawn(async move {
                        let result = if let Some(log_ref) = tool_log {
                            load_tool_call_from_log_ref(&log_ref, tool_call_db_id).await
                        } else if let Some(runtime_handle) = handle
                            && runtime_handle.session_id() == session_id
                        {
                            runtime_handle.load_tool_call(tool_call_db_id).await
                        } else if let Some(store) = home {
                            store.load_tool_call(&session_id, tool_call_db_id).await
                        } else {
                            Err(anyhow::anyhow!("No session store is available"))
                        };
                        match result {
                            Ok(Some(record)) => details.set(Some(record)),
                            Ok(None) => error.set("Tool detail was not found".to_string()),
                            Err(exc) => error.set(format!("{exc:#}")),
                        }
                    });
                },
                "{summary_label}" span { class: "ml-2 text-[var(--text-faint)]", "{item.status}" }
            }
            div { class: "chat-tool-body",
                if let Some(record) = details() {
                    for section in tool_display_sections(&record) {
                        div { class: "chat-tool-section-title", "{section.title}" }
                        pre {
                            class: match section.kind {
                                ToolDisplayKind::Text => "chat-tool-pre is-text",
                                ToolDisplayKind::Code => "chat-tool-pre",
                                ToolDisplayKind::Terminal => "chat-tool-pre is-terminal",
                            },
                            "{section.content}"
                        }
                    }
                    if let Some(run_ref) = subagent_run_ref(&record) {
                        button {
                            class: "subagent-run-button",
                            onclick: move |_| {
                                subagent_run.set(Some(run_ref.clone()));
                            },
                            "View subagent run"
                        }
                    }
                } else if !error().is_empty() {
                    "{error()}"
                } else if item.tool_call_db_id.is_some() {
                    "Loading tool details..."
                } else {
                    div { class: "chat-tool-section-title", "Arguments" }
                    pre { class: "chat-tool-pre", "{pretty_json(&item.metadata)}" }
                }
            }
        }
    }
}

#[component]
fn SubAgentRunDialog(run: SubAgentRunRef, on_close: EventHandler<()>) -> Element {
    let mut timeline = use_signal(Vec::<ChatItemRecord>::new);
    let mut loading = use_signal(|| true);
    let mut error = use_signal(String::new);
    let mut no_previous = use_signal(|| true);
    let mut no_next = use_signal(|| true);
    let local_status = use_signal(String::new);
    let follow = use_signal(|| false);
    let tool_log = run.tool_log_ref();
    let items = timeline();
    let active_reasoning_id = items.iter().enumerate().rev().find_map(|(index, item)| {
        if item.kind != "reasoning" {
            return None;
        }
        (index + 1 == items.len()).then_some(item.id)
    });
    let page_label = timeline_page_label(&items);
    let items_empty = items.is_empty();
    let render_items = items.clone();

    use_effect(use_reactive((&run.child_id, &run.session_db_path), {
        let run = run.clone();
        move |_| {
            let run = run.clone();
            spawn(async move {
                loading.set(true);
                error.set(String::new());
                match load_subagent_latest_page(&run).await {
                    Ok((page, has_older)) => {
                        no_previous.set(!has_older);
                        no_next.set(true);
                        timeline.set(page.items);
                    }
                    Err(exc) => error.set(format!("{exc:#}")),
                }
                loading.set(false);
            });
        }
    }));

    rsx! {
        div { class: "modal-backdrop",
            div { class: "subagent-run-dialog",
                div { class: "subagent-run-header",
                    div {
                        div { class: "subagent-run-title", "Subagent run" }
                        div { class: "subagent-run-subtitle", "{run.child_id}" }
                    }
                    button {
                        class: "settings-close-button",
                        onclick: move |_| on_close.call(()),
                        "×"
                    }
                }
                div { class: "subagent-run-toolbar",
                    button {
                        class: "settings-secondary-button",
                        disabled: loading() || no_previous() || items_empty,
                        onclick: {
                            let run = run.clone();
                            move |_| {
                                let run = run.clone();
                                let current = timeline();
                                spawn(async move {
                                    if loading() {
                                        return;
                                    }
                                    let Some(first_item) = current.first().cloned() else {
                                        return;
                                    };
                                    loading.set(true);
                                    error.set(String::new());
                                    match load_subagent_page(
                                        &run,
                                        &first_item,
                                        TimelinePageDirection::Previous,
                                    ).await {
                                        Ok(page) if !page.items.is_empty() => {
                                            no_previous.set(!page.has_more);
                                            no_next.set(false);
                                            timeline.set(page.items);
                                        }
                                        Ok(_) => no_previous.set(true),
                                        Err(exc) => error.set(format!("{exc:#}")),
                                    }
                                    loading.set(false);
                                });
                            }
                        },
                        "Previous"
                    }
                    button {
                        class: "settings-secondary-button",
                        disabled: loading(),
                        onclick: {
                            let run = run.clone();
                            move |_| {
                                let run = run.clone();
                                spawn(async move {
                                    if loading() {
                                        return;
                                    }
                                    loading.set(true);
                                    error.set(String::new());
                                    match load_subagent_latest_page(&run).await {
                                        Ok((page, has_older)) => {
                                            no_previous.set(!has_older);
                                            no_next.set(true);
                                            timeline.set(page.items);
                                        }
                                        Err(exc) => error.set(format!("{exc:#}")),
                                    }
                                    loading.set(false);
                                });
                            }
                        },
                        "Refresh"
                    }
                    div { class: "subagent-run-page-label", "{page_label}" }
                    button {
                        class: "settings-secondary-button",
                        disabled: loading() || no_next() || items_empty,
                        onclick: {
                            let run = run.clone();
                            move |_| {
                                let run = run.clone();
                                let current = timeline();
                                spawn(async move {
                                    if loading() {
                                        return;
                                    }
                                    let Some(last_item) = current.last().cloned() else {
                                        return;
                                    };
                                    loading.set(true);
                                    error.set(String::new());
                                    match load_subagent_page(
                                        &run,
                                        &last_item,
                                        TimelinePageDirection::Next,
                                    ).await {
                                        Ok(page) if !page.items.is_empty() => {
                                            no_previous.set(false);
                                            no_next.set(!page.has_more);
                                            timeline.set(page.items);
                                        }
                                        Ok(_) => no_next.set(true),
                                        Err(exc) => error.set(format!("{exc:#}")),
                                    }
                                    loading.set(false);
                                });
                            }
                        },
                        "Next"
                    }
                }
                div { class: "subagent-run-content",
                    if loading() && items_empty {
                        div { class: "subagent-run-empty", "Loading subagent timeline..." }
                    } else if !error().is_empty() {
                        div { class: "subagent-run-error", "{error()}" }
                    } else if items_empty {
                        div { class: "subagent-run-empty", "No subagent timeline records." }
                    } else {
                        for item in render_items {
                            ChatItemView {
                                item: item.clone(),
                                expand_reasoning: active_reasoning_id == Some(item.id),
                                home: None,
                                handle: None,
                                tool_log: Some(tool_log.clone()),
                                allow_reset: false,
                                status: local_status,
                                follow,
                                on_reset: move |_| {},
                            }
                        }
                    }
                }
            }
        }
    }
}

async fn load_subagent_latest_page(
    run: &SubAgentRunRef,
) -> anyhow::Result<(TimelinePageLoad, bool)> {
    let db_path = PathBuf::from(&run.session_db_path);
    if !tokio::fs::try_exists(db_path.parent().unwrap_or(&db_path)).await? {
        return Ok((
            TimelinePageLoad {
                items: Vec::new(),
                has_more: false,
            },
            false,
        ));
    }
    let log = RunLog::init(&db_path).await?;
    let mut rows = log
        .load_chat_timeline(&run.child_id, None, TIMELINE_PAGE_SIZE + 1)
        .await?;
    let has_older = rows.len() > TIMELINE_PAGE_SIZE as usize;
    if has_older {
        rows.remove(0);
    }
    Ok((
        TimelinePageLoad {
            items: rows,
            has_more: has_older,
        },
        has_older,
    ))
}

async fn load_subagent_page(
    run: &SubAgentRunRef,
    boundary_item: &ChatItemRecord,
    direction: TimelinePageDirection,
) -> anyhow::Result<TimelinePageLoad> {
    let log = RunLog::init(&PathBuf::from(&run.session_db_path)).await?;
    let rows = match direction {
        TimelinePageDirection::Previous => {
            log.load_chat_timeline_before(
                &run.child_id,
                boundary_item.item_seq,
                TIMELINE_PAGE_SIZE + 1,
            )
            .await?
        }
        TimelinePageDirection::Next => {
            log.load_chat_timeline(
                &run.child_id,
                Some(boundary_item.item_seq),
                TIMELINE_PAGE_SIZE + 1,
            )
            .await?
        }
    };
    Ok(trim_timeline_page(rows, direction))
}

async fn load_tool_call_from_log_ref(
    log_ref: &ToolLogRef,
    tool_call_db_id: i64,
) -> anyhow::Result<Option<ToolCallRecord>> {
    let log = RunLog::init(&PathBuf::from(&log_ref.session_db_path)).await?;
    log.load_tool_call(tool_call_db_id).await
}

#[component]
fn ResetSessionDialog(
    item: ChatItemRecord,
    on_cancel: EventHandler<()>,
    on_confirm: EventHandler<()>,
) -> Element {
    let preview = item.content.chars().take(180).collect::<String>();
    rsx! {
        div { class: "modal-backdrop",
            div { class: "reset-dialog",
                div { class: "reset-dialog-title", "重置到这条输入之前？" }
                div { class: "reset-dialog-copy",
                    "确认后会删除这条用户输入以及它之后的对话记录，并把这条输入放回输入框，方便你修改后继续。"
                }
                div { class: "reset-dialog-preview", "{preview}" }
                div { class: "reset-dialog-actions",
                    button {
                        class: "settings-secondary-button",
                        onclick: move |_| on_cancel.call(()),
                        "取消"
                    }
                    button {
                        class: "settings-danger-button",
                        onclick: move |_| on_confirm.call(()),
                        "确认重置"
                    }
                }
            }
        }
    }
}

#[component]
fn DeleteSessionDialog(
    session: SessionRow,
    on_cancel: EventHandler<()>,
    on_confirm: EventHandler<bool>,
) -> Element {
    let mut delete_workspace = use_signal(|| session.workspace_kind == "managed");
    let workspace_label = if session.workspace_path.trim().is_empty() {
        "No workspace directory".to_string()
    } else {
        session.workspace_path.clone()
    };
    let is_external = session.workspace_kind != "managed";
    rsx! {
        div { class: "modal-backdrop",
            div { class: "reset-dialog",
                div { class: "reset-dialog-title", "删除这个会话？" }
                div { class: "reset-dialog-copy",
                    "确认后会删除会话记录和会话目录。是否删除工作目录由下面的选项决定。"
                }
                div { class: "reset-dialog-preview",
                    div { class: "font-medium text-[var(--text-strong)]", "{session.title}" }
                    div { class: "mt-1 text-xs text-[var(--text-muted)]", "{session.status} · {session.workspace_kind}" }
                    div { class: "mt-1 text-xs text-[var(--text-muted)]", "{workspace_label}" }
                }
                label { class: "delete-session-option",
                    input {
                        r#type: "checkbox",
                        checked: delete_workspace(),
                        disabled: session.workspace_path.trim().is_empty(),
                        onchange: move |event| delete_workspace.set(event.checked()),
                    }
                    span { "删除工作目录" }
                }
                if is_external && delete_workspace() {
                    div { class: "delete-session-warning",
                        "这是外部 workspace。确认后会删除真实项目目录，请确认路径无误。"
                    }
                }
                div { class: "reset-dialog-actions",
                    button {
                        class: "settings-secondary-button",
                        onclick: move |_| on_cancel.call(()),
                        "取消"
                    }
                    button {
                        class: "settings-danger-button",
                        onclick: move |_| on_confirm.call(delete_workspace()),
                        "删除"
                    }
                }
            }
        }
    }
}

fn markdown_to_html(markdown: &str) -> String {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_TASKLISTS);
    options.insert(Options::ENABLE_FOOTNOTES);
    let parser = Parser::new_ext(markdown, options);
    let mut output = String::new();
    html::push_html(&mut output, parser);
    output
}

fn pretty_json(value: &serde_json::Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".into())
}

#[derive(Clone, PartialEq)]
struct ToolDisplaySection {
    title: String,
    content: String,
    kind: ToolDisplayKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToolDisplayKind {
    Text,
    Code,
    Terminal,
}

fn tool_summary_label(tool_name: &str) -> String {
    match tool_name {
        other => format!("Tool: {other}"),
    }
}

fn tool_display_sections(record: &ToolCallRecord) -> Vec<ToolDisplaySection> {
    match record.tool_name.as_str() {
        "subagent" => subagent_display_sections(record),
        "shell_command" => vec![tool_terminal_section(
            "Terminal",
            shell_command_terminal(record),
        )],
        _ => {
            let mut sections = vec![tool_code_section("Arguments", pretty_json(&record.args))];
            if let Some(result) = &record.result_text {
                sections.push(tool_code_section("Result", result.clone()));
            }
            sections
        }
    }
}

fn subagent_display_sections(record: &ToolCallRecord) -> Vec<ToolDisplaySection> {
    let result = subagent_tool_result(record);
    let run_ref = subagent_run_ref(record);
    let task = json_string_field(&record.args, "task")
        .or_else(|| result.as_ref().map(|result| result.task.clone()))
        .unwrap_or_default();
    let mut sections = vec![tool_text_section("Task", task)];
    if let Some(result) = result {
        sections.push(tool_text_section("Status", result.status));
        if !result.final_answer.trim().is_empty() {
            sections.push(tool_text_section("Final answer", result.final_answer));
        }
        sections.push(tool_text_section("Session DB", result.session_db_path));
        sections.push(tool_text_section(
            "Conversation log",
            result.conversation_path,
        ));
    } else if let Some(run_ref) = run_ref {
        sections.push(tool_text_section("Status", record.status.clone()));
        sections.push(tool_text_section("Session DB", run_ref.session_db_path));
        if let Some(conversation_path) = json_string_field(&record.metadata, "conversation_path")
            .or_else(|| json_string_field(&record.args, "conversation_path"))
        {
            sections.push(tool_text_section("Conversation log", conversation_path));
        }
    } else if let Some(result) = &record.result_text {
        sections.push(tool_code_section("Result", result.clone()));
    }
    sections
}

fn subagent_tool_result(record: &ToolCallRecord) -> Option<SubAgentToolResult> {
    if record.tool_name != "subagent" {
        return None;
    }
    let text = record.result_text.as_deref()?;
    serde_json::from_str::<SubAgentToolResult>(text).ok()
}

fn subagent_run_ref(record: &ToolCallRecord) -> Option<SubAgentRunRef> {
    if record.tool_name != "subagent" {
        return None;
    }
    if let Some(result) = subagent_tool_result(record) {
        return Some(SubAgentRunRef {
            child_id: result.child_id,
            session_db_path: result.session_db_path,
        });
    }
    let child_id = json_string_field(&record.metadata, "child_id")
        .or_else(|| json_string_field(&record.args, "child_id"))?;
    let session_db_path = json_string_field(&record.metadata, "session_db_path")
        .or_else(|| json_string_field(&record.args, "session_db_path"))?;
    Some(SubAgentRunRef {
        child_id,
        session_db_path,
    })
}

fn tool_text_section(title: impl Into<String>, content: impl Into<String>) -> ToolDisplaySection {
    ToolDisplaySection {
        title: title.into(),
        content: content.into(),
        kind: ToolDisplayKind::Text,
    }
}

fn tool_code_section(title: impl Into<String>, content: impl Into<String>) -> ToolDisplaySection {
    ToolDisplaySection {
        title: title.into(),
        content: content.into(),
        kind: ToolDisplayKind::Code,
    }
}

fn tool_terminal_section(
    title: impl Into<String>,
    content: impl Into<String>,
) -> ToolDisplaySection {
    ToolDisplaySection {
        title: title.into(),
        content: content.into(),
        kind: ToolDisplayKind::Terminal,
    }
}

fn json_string_field(value: &serde_json::Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

fn shell_command_terminal(record: &ToolCallRecord) -> String {
    let command = json_string_field(&record.args, "command").unwrap_or_default();
    let mut output = String::new();
    output.push_str("$ ");
    output.push_str(&command);
    output.push('\n');

    let result = record
        .result_text
        .as_deref()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok());
    if let Some(result) = result {
        if let Some(stderr) = result.get("stderr").and_then(serde_json::Value::as_str)
            && !stderr.is_empty()
        {
            output.push_str("[stderr]\n");
            output.push_str(stderr);
            if !stderr.ends_with('\n') {
                output.push('\n');
            }
        }
        if let Some(stdout) = result.get("stdout").and_then(serde_json::Value::as_str)
            && !stdout.is_empty()
        {
            if output.lines().count() > 1 && !output.ends_with('\n') {
                output.push('\n');
            }
            output.push_str(stdout);
            if !stdout.ends_with('\n') {
                output.push('\n');
            }
        }
        if let Some(error) = result.get("error").and_then(serde_json::Value::as_str) {
            output.push_str("\n[error]\n");
            output.push_str(error);
            output.push('\n');
        }
        if let Some(returncode) = result.get("returncode").and_then(serde_json::Value::as_i64) {
            output.push_str(&format!("\n[exit {returncode}]\n"));
        }
    } else if let Some(result_text) = &record.result_text
        && !result_text.trim().is_empty()
    {
        output.push('\n');
        output.push_str(result_text);
    }

    output
}

fn start_new_chat(
    mut runtime: Signal<Option<Arc<AgentRuntime>>>,
    mut handle: Signal<Option<RuntimeHandle>>,
    mut selected_session: Signal<Option<String>>,
    mut timeline: Signal<Vec<ChatItemRecord>>,
    mut status: Signal<String>,
) {
    let runtime_to_stop = runtime();
    spawn(async move {
        if let Some(rt) = runtime_to_stop {
            let _ = rt.shutdown().await;
        }
        runtime.set(None);
        handle.set(None);
        selected_session.set(None);
        timeline.set(Vec::new());
        status.set("Ready for a new chat".to_string());
    });
}

#[allow(clippy::too_many_arguments)]
fn open_project_session(
    home: Signal<Option<DataHome>>,
    mut runtime: Signal<Option<Arc<AgentRuntime>>>,
    mut handle: Signal<Option<RuntimeHandle>>,
    mut selected_session: Signal<Option<String>>,
    sessions: Signal<Vec<SessionRow>>,
    mut timeline: Signal<Vec<ChatItemRecord>>,
    mut timeline_follow: Signal<bool>,
    mut status: Signal<String>,
) {
    let Some(workspace_text) = choose_directory(String::new()) else {
        return;
    };
    let Some(store) = home() else {
        status.set("Data home is not ready".to_string());
        return;
    };
    let runtime_to_stop = runtime();
    let workspace = PathBuf::from(workspace_text);

    spawn(async move {
        if let Some(rt) = runtime_to_stop {
            let _ = rt.shutdown().await;
        }
        status.set(format!("Opening project {}", path_string(&workspace)));
        let rt = match AgentRuntime::new(AgentRuntimeOptions {
            data_home: Some(store.root().to_path_buf()),
            workspace: Some(workspace),
            ..Default::default()
        }) {
            Ok(rt) => Arc::new(rt),
            Err(exc) => {
                status.set(format!("Runtime failed: {exc:#}"));
                return;
            }
        };
        let runtime_handle = match rt.start().await {
            Ok(handle) => handle,
            Err(exc) => {
                status.set(format!("Runtime failed: {exc:#}"));
                return;
            }
        };
        let sid = runtime_handle.session_id().to_string();
        selected_session.set(Some(sid.clone()));
        timeline_follow.set(true);
        timeline.set(Vec::new());
        install_runtime_notifications(runtime_handle.clone(), sessions, timeline, selected_session);
        runtime.set(Some(rt));
        handle.set(Some(runtime_handle.clone()));
        refresh_runtime_sessions(runtime_handle.clone(), sessions).await;
        refresh_runtime_timeline(runtime_handle, sid, timeline).await;
        status.set("Project opened".to_string());
    });
}

fn select_runtime_model(
    home: Signal<Option<DataHome>>,
    handle: Signal<Option<RuntimeHandle>>,
    selected_session: Signal<Option<String>>,
    mut status: Signal<String>,
    mut current_model_id: Signal<String>,
    model_rows: Signal<Vec<ModelRow>>,
    model_id: String,
) {
    current_model_id.set(model_id.clone());
    spawn(async move {
        if let Some(store) = home() {
            if let Err(exc) = store.set_default_model(&model_id).await {
                status.set(format!("Default model save failed: {exc:#}"));
                return;
            }
            if let Some(session_id) = selected_session()
                && let Err(exc) = store.set_session_model(&session_id, &model_id).await
            {
                status.set(format!("Model selection save failed: {exc:#}"));
                return;
            }
            refresh_home_models(store, model_rows).await;
        }
        if let Some(runtime_handle) = handle()
            && let Err(exc) = runtime_handle.set_model(model_id.clone()).await
        {
            status.set(format!("Model switch failed: {exc:#}"));
            return;
        }
        status.set("Model selected and set as default".to_string());
    });
}

fn report_terminal_error(message: &str) {
    eprintln!("{message}");
    tracing::error!("{message}");
}

#[allow(clippy::too_many_arguments)]
fn submit_input(
    home: Signal<Option<DataHome>>,
    mut runtime: Signal<Option<Arc<AgentRuntime>>>,
    mut handle: Signal<Option<RuntimeHandle>>,
    mut selected_session: Signal<Option<String>>,
    sessions: Signal<Vec<SessionRow>>,
    timeline: Signal<Vec<ChatItemRecord>>,
    mut status: Signal<String>,
    mut is_running: Signal<bool>,
    mut stop_requested: Signal<bool>,
    current_model_id: Signal<String>,
    model_rows: Signal<Vec<ModelRow>>,
    attachments: Signal<Vec<AttachmentDraft>>,
    mut timeline_follow: Signal<bool>,
    text: String,
) {
    let attachment_items = attachments();
    if attachments_include_image(&attachment_items)
        && !active_model_supports_image_input(&model_rows(), &current_model_id())
    {
        status.set(
            "Current model does not support image input. Switch to a vision model before sending images."
                .to_string(),
        );
        return;
    }
    let input = match build_agent_input(text, &attachment_items) {
        Ok(input) => input,
        Err(message) => {
            status.set(message);
            return;
        }
    };
    if is_running() {
        status.set("Agent is still running. Stop it before sending another message.".to_string());
        return;
    }
    is_running.set(true);
    stop_requested.set(false);
    timeline_follow.set(true);
    if let Some(runtime_handle) = handle()
        && selected_session()
            .as_deref()
            .map(|id| id == runtime_handle.session_id())
            .unwrap_or(true)
    {
        let input = input.clone();
        spawn(async move {
            let session_id = runtime_handle.session_id().to_string();
            let model_id = current_model_id();
            if !model_id.trim().is_empty()
                && let Err(exc) = runtime_handle.set_model(model_id).await
            {
                let message = format!("Model switch failed: {exc:#}");
                report_terminal_error(&message);
                status.set(message);
                stop_requested.set(false);
                is_running.set(false);
                return;
            }
            match runtime_handle.send_input_and_wait(input, 4096).await {
                Ok(result) => {
                    refresh_runtime_timeline(runtime_handle, session_id, timeline).await;
                    status.set(run_finished_status(result.status).to_string());
                }
                Err(exc) => {
                    let message = format!("Send failed: {exc:#}");
                    report_terminal_error(&message);
                    status.set(message);
                }
            }
            stop_requested.set(false);
            is_running.set(false);
        });
        return;
    }
    let Some(store) = home() else {
        status.set("Data home is not ready".to_string());
        stop_requested.set(false);
        is_running.set(false);
        return;
    };
    spawn(async move {
        status.set("Starting AgentRuntime...".to_string());
        let rt = match AgentRuntime::new(AgentRuntimeOptions {
            data_home: Some(store.root().to_path_buf()),
            session: selected_session(),
            ..Default::default()
        }) {
            Ok(rt) => Arc::new(rt),
            Err(exc) => {
                let message = format!("Runtime failed: {exc:#}");
                report_terminal_error(&message);
                status.set(message);
                stop_requested.set(false);
                is_running.set(false);
                return;
            }
        };
        let runtime_handle = match rt.start().await {
            Ok(handle) => handle,
            Err(exc) => {
                let message = format!("Runtime failed: {exc:#}");
                report_terminal_error(&message);
                status.set(message);
                stop_requested.set(false);
                is_running.set(false);
                return;
            }
        };
        let sid = runtime_handle.session_id().to_string();
        selected_session.set(Some(sid.clone()));
        install_runtime_notifications(runtime_handle.clone(), sessions, timeline, selected_session);
        runtime.set(Some(rt));
        handle.set(Some(runtime_handle.clone()));
        let model_id = current_model_id();
        if !model_id.trim().is_empty()
            && let Err(exc) = runtime_handle.set_model(model_id).await
        {
            let message = format!("Model switch failed: {exc:#}");
            report_terminal_error(&message);
            status.set(message);
            stop_requested.set(false);
            is_running.set(false);
            return;
        }
        status.set("Running".to_string());
        match runtime_handle.send_input_and_wait(input, 4096).await {
            Ok(result) => {
                refresh_runtime_sessions(runtime_handle.clone(), sessions).await;
                refresh_runtime_timeline(runtime_handle, sid, timeline).await;
                status.set(run_finished_status(result.status).to_string());
            }
            Err(exc) => {
                let message = format!("Send failed: {exc:#}");
                report_terminal_error(&message);
                status.set(message);
            }
        }
        stop_requested.set(false);
        is_running.set(false);
    });
}

fn run_finished_status(status: AgentRunStatus) -> &'static str {
    match status {
        AgentRunStatus::Completed => "Ready",
        AgentRunStatus::StopRequested => "Stopped after current turn",
        AgentRunStatus::MaxTurns => "Stopped at turn limit",
    }
}

fn request_stop(
    handle: Signal<Option<RuntimeHandle>>,
    mut status: Signal<String>,
    mut stop_requested: Signal<bool>,
    hotkey_label: String,
) {
    if stop_requested() {
        return;
    }
    let Some(runtime_handle) = handle() else {
        status.set("No running AgentRuntime is available".to_string());
        return;
    };
    stop_requested.set(true);
    let hotkey_label = if hotkey_label.trim().is_empty() {
        "Ctrl+Alt+Esc".to_string()
    } else {
        hotkey_label.trim().to_string()
    };
    status.set(format!(
        "Stopping after the current turn... ({hotkey_label})"
    ));
    spawn(async move {
        if let Err(exc) = runtime_handle.interrupt().await {
            stop_requested.set(false);
            status.set(format!("Stop request failed: {exc:#}"));
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn stop_sidebar_session(
    home: Signal<Option<DataHome>>,
    mut runtime: Signal<Option<Arc<AgentRuntime>>>,
    mut handle: Signal<Option<RuntimeHandle>>,
    sessions: Signal<Vec<SessionRow>>,
    timeline: Signal<Vec<ChatItemRecord>>,
    selected_session: Signal<Option<String>>,
    mut status: Signal<String>,
    mut is_running: Signal<bool>,
    mut stop_requested: Signal<bool>,
    session_id: String,
) {
    let active_handle = handle();
    let active_runtime = runtime();
    let store = home();
    status.set(format!("Stopping session {session_id}..."));
    spawn(async move {
        let result = if active_handle
            .as_ref()
            .map(|runtime_handle| runtime_handle.session_id() == session_id)
            .unwrap_or(false)
        {
            if let Some(rt) = active_runtime {
                rt.shutdown().await
            } else if let Some(runtime_handle) = active_handle {
                runtime_handle.stop().await
            } else {
                Ok(())
            }
        } else if let Some(store) = store.as_ref() {
            store
                .update_session_status(&session_id, SessionStatus::Stopped)
                .await
        } else {
            Err(anyhow::anyhow!(
                "No active runtime or data home is available"
            ))
        };

        match result {
            Ok(()) => {
                if handle()
                    .as_ref()
                    .map(|runtime_handle| runtime_handle.session_id() == session_id)
                    .unwrap_or(false)
                {
                    runtime.set(None);
                    handle.set(None);
                    is_running.set(false);
                    stop_requested.set(false);
                }
                if let Some(store) = store {
                    refresh_home_sessions(store.clone(), sessions).await;
                    if selected_session().as_deref() == Some(session_id.as_str()) {
                        refresh_home_timeline(store, session_id, timeline).await;
                    }
                }
                status.set("Session stopped".to_string());
            }
            Err(exc) => {
                status.set(format!("Stop session failed: {exc:#}"));
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn restart_session_runtime(
    home: Signal<Option<DataHome>>,
    mut runtime: Signal<Option<Arc<AgentRuntime>>>,
    mut handle: Signal<Option<RuntimeHandle>>,
    mut selected_session: Signal<Option<String>>,
    sessions: Signal<Vec<SessionRow>>,
    timeline: Signal<Vec<ChatItemRecord>>,
    mut timeline_follow: Signal<bool>,
    mut status: Signal<String>,
    mut is_running: Signal<bool>,
    mut stop_requested: Signal<bool>,
    model_rows: Signal<Vec<ModelRow>>,
    mut current_model_id: Signal<String>,
    session: SessionRow,
) {
    if is_running() || is_session_running(&session) {
        status.set("Stop the current run before restarting the session runtime".to_string());
        return;
    }
    let Some(store) = home() else {
        status.set("Data home is not ready".to_string());
        return;
    };
    let runtime_to_stop = runtime();
    let session_id = session.id.clone();
    status.set(format!(
        "Restarting session runtime for {}...",
        session.title
    ));
    spawn(async move {
        if let Some(rt) = runtime_to_stop
            && let Err(exc) = rt.shutdown().await
        {
            status.set(format!("Stop current runtime failed: {exc:#}"));
            return;
        }

        runtime.set(None);
        handle.set(None);
        is_running.set(false);
        stop_requested.set(false);

        let rt = match AgentRuntime::new(AgentRuntimeOptions {
            data_home: Some(store.root().to_path_buf()),
            session: Some(session_id.clone()),
            ..Default::default()
        }) {
            Ok(rt) => Arc::new(rt),
            Err(exc) => {
                status.set(format!("Runtime failed: {exc:#}"));
                return;
            }
        };
        let runtime_handle = match rt.start().await {
            Ok(handle) => handle,
            Err(exc) => {
                status.set(format!("Runtime failed: {exc:#}"));
                return;
            }
        };
        let sid = runtime_handle.session_id().to_string();
        selected_session.set(Some(sid.clone()));
        current_model_id.set(active_session_model_id(
            &model_rows(),
            &session.current_model_id,
        ));
        timeline_follow.set(true);
        install_runtime_notifications(runtime_handle.clone(), sessions, timeline, selected_session);
        runtime.set(Some(rt));
        handle.set(Some(runtime_handle.clone()));
        refresh_runtime_sessions(runtime_handle.clone(), sessions).await;
        refresh_runtime_timeline(runtime_handle, sid, timeline).await;
        status.set("Session runtime restarted".to_string());
    });
}

fn open_session_workspace(session: SessionRow, mut status: Signal<String>) {
    let workspace = session.workspace_path.trim();
    if workspace.is_empty() {
        status.set("This session has no workspace path".to_string());
        return;
    }
    let path = PathBuf::from(workspace);
    if !path.exists() {
        status.set(format!("Workspace does not exist: {}", path_string(&path)));
        return;
    }
    match open_path_in_file_manager(&path) {
        Ok(()) => status.set(format!("Opened workspace: {}", path_string(&path))),
        Err(exc) => status.set(format!("Open workspace failed: {exc:#}")),
    }
}

fn open_path_in_file_manager(path: &std::path::Path) -> anyhow::Result<()> {
    let mut command = file_manager_command(path)?;
    command.spawn()?;
    Ok(())
}

fn file_manager_command(path: &std::path::Path) -> anyhow::Result<std::process::Command> {
    #[cfg(target_os = "windows")]
    {
        let mut command = std::process::Command::new("explorer.exe");
        command.arg(windows_explorer_path(path));
        return Ok(command);
    }

    #[cfg(target_os = "macos")]
    {
        let mut command = std::process::Command::new("open");
        command.arg(path);
        return Ok(command);
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(path);
        return Ok(command);
    }

    #[cfg(not(any(windows, target_os = "macos", unix)))]
    {
        let _ = path;
        anyhow::bail!("opening folders is not supported on this platform");
    }
}

#[cfg(target_os = "windows")]
fn windows_explorer_path(path: &std::path::Path) -> String {
    let mut value = path.to_string_lossy().replace('/', "\\");
    if let Some(stripped) = value.strip_prefix(r"\\?\") {
        value = stripped.to_string();
    }
    value
}

#[allow(clippy::too_many_arguments)]
fn delete_sidebar_session(
    home: Signal<Option<DataHome>>,
    mut runtime: Signal<Option<Arc<AgentRuntime>>>,
    mut handle: Signal<Option<RuntimeHandle>>,
    sessions: Signal<Vec<SessionRow>>,
    mut timeline: Signal<Vec<ChatItemRecord>>,
    mut selected_session: Signal<Option<String>>,
    mut status: Signal<String>,
    mut is_running: Signal<bool>,
    mut stop_requested: Signal<bool>,
    session_id: String,
    delete_workspace: bool,
) {
    let Some(store) = home() else {
        status.set("Data home is not ready".to_string());
        return;
    };
    let active_handle = handle();
    let active_runtime = runtime();
    status.set(format!("Deleting session {session_id}..."));
    spawn(async move {
        let is_active = active_handle
            .as_ref()
            .map(|runtime_handle| runtime_handle.session_id() == session_id)
            .unwrap_or(false);
        if is_active {
            let result = if let Some(rt) = active_runtime {
                rt.shutdown().await
            } else if let Some(runtime_handle) = active_handle {
                runtime_handle.stop().await
            } else {
                Ok(())
            };
            if let Err(exc) = result {
                status.set(format!("Stop session before delete failed: {exc:#}"));
                return;
            }
        }

        match delete_session_from_database(store.clone(), &session_id, delete_workspace).await {
            Ok(result) => {
                if is_active {
                    runtime.set(None);
                    handle.set(None);
                    is_running.set(false);
                    stop_requested.set(false);
                }
                if selected_session().as_deref() == Some(session_id.as_str()) {
                    selected_session.set(None);
                    timeline.set(Vec::new());
                }
                refresh_home_sessions(store, sessions).await;
                if result.cleanup_errors.is_empty() {
                    status.set("Session deleted".to_string());
                } else {
                    status.set(format!(
                        "Session deleted, but cleanup left {} item(s): {}",
                        result.cleanup_errors.len(),
                        result.cleanup_errors.join("; ")
                    ));
                }
            }
            Err(exc) => {
                status.set(format!("Delete session failed: {exc:#}"));
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn reset_session_from_user_message(
    home: Signal<Option<DataHome>>,
    handle: Signal<Option<RuntimeHandle>>,
    selected_session: Signal<Option<String>>,
    sessions: Signal<Vec<SessionRow>>,
    timeline: Signal<Vec<ChatItemRecord>>,
    mut input: Signal<String>,
    mut attachments: Signal<Vec<AttachmentDraft>>,
    mut status: Signal<String>,
    is_running: Signal<bool>,
    item: ChatItemRecord,
) {
    if is_synthetic_user_item(&item) {
        status.set("Synthetic user observations cannot be used as reset points".to_string());
        return;
    }
    if is_running() {
        status.set("Stop the current Agent run before resetting history".to_string());
        return;
    }
    let session_id = item.session_id.clone();
    status.set("Resetting conversation...".to_string());
    spawn(async move {
        let result = if let Some(runtime_handle) = handle()
            && runtime_handle.session_id() == session_id
        {
            runtime_handle.reset_from_user_chat_item(item.id).await
        } else if let Some(store) = home() {
            store
                .reset_session_from_user_chat_item(&session_id, item.id)
                .await
        } else {
            Err(anyhow::anyhow!("No session store is available"))
        };

        match result {
            Ok(Some(text)) => {
                input.set(text.clone());
                set_composer_input_dom(text);
                attachments.set(Vec::new());
                if let Some(runtime_handle) = handle()
                    && runtime_handle.session_id() == session_id
                {
                    refresh_runtime_sessions(runtime_handle.clone(), sessions).await;
                    refresh_runtime_timeline(runtime_handle, session_id, timeline).await;
                } else if let Some(store) = home() {
                    refresh_home_sessions(store.clone(), sessions).await;
                    refresh_home_timeline(store, session_id, timeline).await;
                }
                status
                    .set("Conversation reset. Edit the restored input and send again.".to_string());
            }
            Ok(None) => {
                status.set("Reset target was not found".to_string());
                if let Some(selected) = selected_session()
                    && let Some(store) = home()
                {
                    refresh_home_timeline(store, selected, timeline).await;
                }
            }
            Err(exc) => {
                status.set(format!("Reset failed: {exc:#}"));
            }
        }
    });
}

fn install_runtime_notifications(
    runtime_handle: RuntimeHandle,
    sessions: Signal<Vec<SessionRow>>,
    timeline: Signal<Vec<ChatItemRecord>>,
    selected_session: Signal<Option<String>>,
) {
    let mut rx = runtime_handle.subscribe();
    spawn(async move {
        loop {
            match rx.recv().await {
                Ok(notification) => {
                    let notification_sid = notification_session_id(&notification);
                    refresh_runtime_sessions(runtime_handle.clone(), sessions).await;
                    if selected_session().as_deref() == Some(notification_sid.as_str()) {
                        refresh_runtime_timeline(
                            runtime_handle.clone(),
                            notification_sid,
                            timeline,
                        )
                        .await;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    refresh_runtime_sessions(runtime_handle.clone(), sessions).await;
                    if let Some(session_id) = selected_session() {
                        refresh_runtime_timeline(runtime_handle.clone(), session_id, timeline)
                            .await;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

async fn refresh_runtime_sessions(handle: RuntimeHandle, mut sessions: Signal<Vec<SessionRow>>) {
    if let Ok(rows) = handle.list_sessions().await {
        sessions.set(rows.into_iter().map(session_row).collect());
    }
}

async fn refresh_home_sessions(store: DataHome, mut sessions: Signal<Vec<SessionRow>>) {
    if let Ok(rows) = store.list_sessions().await {
        sessions.set(rows.into_iter().map(session_row).collect());
    }
}

async fn refresh_home_providers(store: DataHome, mut provider_rows: Signal<Vec<ProviderRow>>) {
    if let Ok(rows) = list_provider_rows(&store).await {
        provider_rows.set(rows);
    }
}

async fn refresh_home_models(store: DataHome, mut model_rows: Signal<Vec<ModelRow>>) {
    if let Ok(rows) = list_model_rows(&store).await {
        model_rows.set(rows);
    }
}

async fn refresh_home_mcp_servers(store: DataHome, mut mcp_server_rows: Signal<Vec<McpServerRow>>) {
    if let Ok(rows) = list_mcp_server_rows(&store).await {
        mcp_server_rows.set(rows);
    }
}

async fn refresh_runtime_timeline(
    handle: RuntimeHandle,
    session_id: String,
    mut timeline: Signal<Vec<ChatItemRecord>>,
) {
    if let Ok(items) = handle
        .load_chat_timeline(&session_id, None, TIMELINE_PAGE_SIZE)
        .await
    {
        timeline.set(items);
    }
}

async fn refresh_home_timeline(
    store: DataHome,
    session_id: String,
    mut timeline: Signal<Vec<ChatItemRecord>>,
) {
    if let Ok(items) = store
        .load_chat_timeline(&session_id, None, TIMELINE_PAGE_SIZE)
        .await
    {
        timeline.set(items);
    }
}

fn session_row(row: dolores_core::storage::SessionSummary) -> SessionRow {
    let title = if !row.name.trim().is_empty() && row.name != "New session" {
        row.name
    } else if !row.initial_user_text.trim().is_empty() {
        row.initial_user_text.chars().take(64).collect::<String>()
    } else if !row.last_message_preview.trim().is_empty() {
        row.last_message_preview
            .chars()
            .take(64)
            .collect::<String>()
    } else {
        "New session".into()
    };
    SessionRow {
        id: row.id,
        title,
        status: row.status.as_str().to_string(),
        current_model_id: row.current_model_id,
        workspace_kind: row.workspace_kind.as_str().to_string(),
        workspace_path: row.workspace_path,
    }
}

fn is_session_running(session: &SessionRow) -> bool {
    session.status.eq_ignore_ascii_case("running")
}

fn filtered_sessions(sessions: &[SessionRow], query: &str) -> Vec<SessionRow> {
    let tokens = query
        .split_whitespace()
        .map(|token| token.to_ascii_lowercase())
        .filter(|token| !token.is_empty())
        .collect::<Vec<_>>();
    if tokens.is_empty() {
        return sessions.to_vec();
    }

    sessions
        .iter()
        .filter(|session| {
            let searchable = session_search_text(session);
            tokens.iter().all(|token| searchable.contains(token))
        })
        .cloned()
        .collect()
}

fn session_search_text(session: &SessionRow) -> String {
    [
        session.id.as_str(),
        session.title.as_str(),
        session.status.as_str(),
        session.current_model_id.as_str(),
        session.workspace_kind.as_str(),
        session.workspace_path.as_str(),
    ]
    .join(" ")
    .to_ascii_lowercase()
}

fn session_monogram(title: &str) -> String {
    title
        .trim()
        .chars()
        .find(|ch| !ch.is_whitespace())
        .map(|ch| ch.to_uppercase().collect::<String>())
        .unwrap_or_else(|| "?".to_string())
}

fn selected_session_title(sessions: &[SessionRow], selected_session: Option<String>) -> String {
    selected_session
        .and_then(|id| {
            sessions
                .iter()
                .find(|session| session.id == id)
                .map(|session| session.title.clone())
        })
        .unwrap_or_else(|| "Dolores".to_string())
}

fn notification_session_id(notification: &dolores_core::runtime::RuntimeNotification) -> String {
    match notification {
        dolores_core::runtime::RuntimeNotification::Started { session_id }
        | dolores_core::runtime::RuntimeNotification::Stopped { session_id }
        | dolores_core::runtime::RuntimeNotification::RunStarted { session_id, .. }
        | dolores_core::runtime::RuntimeNotification::RunFinished { session_id, .. }
        | dolores_core::runtime::RuntimeNotification::AgentEvent { session_id, .. }
        | dolores_core::runtime::RuntimeNotification::DataChanged { session_id, .. }
        | dolores_core::runtime::RuntimeNotification::Error { session_id, .. } => {
            session_id.clone()
        }
    }
}

async fn open_data_home(
    path: PathBuf,
    mut home: Signal<Option<DataHome>>,
    sessions: Signal<Vec<SessionRow>>,
    mut timeline: Signal<Vec<ChatItemRecord>>,
    mut selected_session: Signal<Option<String>>,
    provider_rows: Signal<Vec<ProviderRow>>,
    model_rows: Signal<Vec<ModelRow>>,
    mcp_server_rows: Signal<Vec<McpServerRow>>,
    mut status: Signal<String>,
) {
    status.set(format!("Opening {}", path_string(&path)));
    match DataHome::open(path).await {
        Ok(store) => {
            refresh_home_sessions(store.clone(), sessions).await;
            refresh_home_providers(store.clone(), provider_rows).await;
            refresh_home_models(store.clone(), model_rows).await;
            refresh_home_mcp_servers(store.clone(), mcp_server_rows).await;
            timeline.set(Vec::new());
            selected_session.set(None);
            home.set(Some(store));
            status.set("Ready".to_string());
        }
        Err(exc) => {
            home.set(None);
            status.set(format!("Data home failed: {exc:#}"));
        }
    }
}

fn path_string(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn choose_directory(current_value: String) -> Option<String> {
    let mut dialog = FileDialog::new();
    let current = current_value.trim();
    if !current.is_empty() {
        dialog = dialog.set_directory(current);
    }
    dialog.pick_folder().map(|path| path_string(&path))
}
