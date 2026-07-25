mod commands;

use commands::{SidecarWindowBounds, SidecarWindowPosition, SidecarWindowSettings};
use tauri::{
    AppHandle, LogicalPosition, Manager, Runtime, WebviewWindow, WindowEvent,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

const MAIN_WINDOW: &str = "main";
const BUBBLE_WINDOW: &str = "bubble";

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
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app);
        }))
        .on_menu_event(|app, event| match event.id().as_ref() {
            "bubble-show" => show_main_window(app),
            "bubble-close" => hide_bubble_window(app),
            _ => {}
        })
        .setup(|app| {
            setup_tray(app.handle())?;
            setup_close_to_tray(app.handle());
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
            commands::detect_node_runtime,
            commands::get_session_model_settings,
            commands::get_agent_plan,
            commands::get_session_resource_settings,
            commands::interrupt_session,
            commands::install_mcp_server,
            commands::install_node_runtime,
            commands::list_rules,
            commands::list_pending_agent_input,
            commands::list_reference_directory,
            commands::list_child_sessions,
            commands::list_session_references,
            commands::list_sessions,
            commands::load_session_page_size,
            commands::load_settings_overview,
            commands::load_session_timeline,
            commands::load_session_timeline_before,
            commands::load_session_stream_preview,
            commands::load_subagent_timeline,
            commands::load_tool_call,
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
            popup_bubble_menu
        ])
        .run(tauri::generate_context!())
        .expect("failed to run Dolores Sidecar");
}

#[tauri::command]
fn popup_bubble_menu(window: WebviewWindow, x: f64, y: f64) -> Result<(), String> {
    let show = MenuItem::with_id(&window, "bubble-show", "Show", true, None::<&str>)
        .map_err(|error| error.to_string())?;
    let close = MenuItem::with_id(&window, "bubble-close", "Close", true, None::<&str>)
        .map_err(|error| error.to_string())?;
    let menu = Menu::with_items(&window, &[&show, &close]).map_err(|error| error.to_string())?;
    window
        .popup_menu_at(&menu, LogicalPosition::new(x, y))
        .map_err(|error| error.to_string())
}

fn setup_tray<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "show", "Show", true, None::<&str>)?;
    let bubble = MenuItem::with_id(app, "bubble", "Collapse to bubble", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &bubble, &quit])?;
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
            "show" => show_main_window(app),
            "bubble" => show_bubble_window(app),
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
                show_main_window(tray.app_handle());
            }
        })
        .build(app)?;

    Ok(())
}

fn setup_close_to_tray<R: Runtime>(app: &AppHandle<R>) {
    if let Some(main) = app.get_webview_window(MAIN_WINDOW) {
        let app = app.clone();
        main.on_window_event(move |event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
                    let _ = window.hide();
                }
            }
        });
    }
}

fn show_main_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(bubble) = app.get_webview_window(BUBBLE_WINDOW) {
        save_bubble_position(&bubble);
        let _ = bubble.hide();
    }
    if let Some(main) = app.get_webview_window(MAIN_WINDOW) {
        let _ = main.show();
        let _ = main.set_focus();
        save_main_window_state(&main, "main");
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
