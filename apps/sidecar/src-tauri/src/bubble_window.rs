//! Window-mode transitions and monitor-aware placement belong to the host.
use crate::{BUBBLE_WINDOW, MAIN_WINDOW, commands};
use tauri::{
    AppHandle, LogicalPosition, LogicalSize, Manager, PhysicalPosition, PhysicalSize, Runtime,
};
use tokio::sync::Mutex;

pub(crate) static MODE_LOCK: Mutex<()> = Mutex::const_new(());
const BUBBLE_SIZE: f64 = 72.0;

pub(crate) fn visible_position(
    desired: PhysicalPosition<i32>,
    size: PhysicalSize<u32>,
    origin: PhysicalPosition<i32>,
    area: PhysicalSize<u32>,
) -> PhysicalPosition<i32> {
    let x = i64::from(origin.x) + 8;
    let y = i64::from(origin.y) + 8;
    let right = (i64::from(origin.x) + i64::from(area.width) - i64::from(size.width) - 8).max(x);
    let bottom = (i64::from(origin.y) + i64::from(area.height) - i64::from(size.height) - 8).max(y);
    PhysicalPosition::new(
        i64::from(desired.x).clamp(x, right) as i32,
        i64::from(desired.y).clamp(y, bottom) as i32,
    )
}

pub(crate) async fn enter<R: Runtime>(
    app: &AppHandle<R>,
    anchor: Option<LogicalPosition<f64>>,
) -> Result<commands::SidecarWindowSettings, String> {
    let _transition = MODE_LOCK.lock().await;
    let main = app
        .get_webview_window(MAIN_WINDOW)
        .ok_or("Main window is unavailable")?;
    let bubble = app
        .get_webview_window(BUBBLE_WINDOW)
        .ok_or("Bubble window is unavailable")?;
    let saved = commands::load_sidecar_window_state().await?;
    let main_position = main.outer_position().map_err(|error| error.to_string())?;
    let main_size = main.outer_size().map_err(|error| error.to_string())?;
    let scale = main.scale_factor().map_err(|error| error.to_string())?;
    let desired = if let Some(position) = saved.bubble_position.as_ref() {
        PhysicalPosition::new(position.x, position.y)
    } else if let Some(anchor) = anchor {
        PhysicalPosition::new(
            main_position.x + ((anchor.x - BUBBLE_SIZE / 2.0) * scale).round() as i32,
            main_position.y + ((anchor.y - BUBBLE_SIZE / 2.0) * scale).round() as i32,
        )
    } else {
        PhysicalPosition::new(
            main_position.x + main_size.width as i32 - (BUBBLE_SIZE * scale).round() as i32 - 12,
            main_position.y + 48,
        )
    };
    let monitor = main
        .monitor_from_point(desired.x as f64, desired.y as f64)
        .map_err(|error| error.to_string())?
        .or(main.current_monitor().map_err(|error| error.to_string())?)
        .or(main.primary_monitor().map_err(|error| error.to_string())?)
        .ok_or("No monitor is available for the bubble")?;
    let area = monitor.work_area();
    let pixels = (BUBBLE_SIZE * monitor.scale_factor()).round() as u32;
    let position = visible_position(
        desired,
        PhysicalSize::new(pixels, pixels),
        area.position,
        area.size,
    );
    bubble
        .set_shadow(false)
        .map_err(|error| error.to_string())?;
    bubble
        .set_position(position)
        .map_err(|error| error.to_string())?;
    bubble
        .set_size(LogicalSize::new(BUBBLE_SIZE, BUBBLE_SIZE))
        .map_err(|error| error.to_string())?;
    // Moving to a monitor with another scale factor changes the physical size.
    let position = visible_position(
        position,
        bubble.outer_size().map_err(|error| error.to_string())?,
        area.position,
        area.size,
    );
    bubble
        .set_position(position)
        .map_err(|error| error.to_string())?;
    bubble
        .set_always_on_top(true)
        .map_err(|error| error.to_string())?;
    bubble.unminimize().map_err(|error| error.to_string())?;
    bubble.show().map_err(|error| error.to_string())?;

    let result = async {
        #[cfg(windows)]
        crate::ensure_bubble_ready(app, &bubble).await?;
        let maximized = main.is_maximized().map_err(|error| error.to_string())?;
        let state = commands::SidecarWindowSettings {
            mode: Some("bubble".to_string()),
            main: if maximized {
                None
            } else {
                Some(crate::window_bounds::capture(&main)?)
            },
            main_maximized: Some(maximized),
            bubble_position: Some(commands::SidecarWindowPosition {
                x: position.x,
                y: position.y,
            }),
        };
        commands::save_sidecar_window_state_patch(state)
            .await
            .map_err(|error| error.to_string())?;
        // Keep the primary UI available until placement and rendering succeed.
        main.hide().map_err(|error| error.to_string())?;
        let _ = bubble.set_focus();
        commands::load_sidecar_window_state().await
    }
    .await;
    if result.is_err() {
        let _ = bubble.hide();
        let _ = main.show();
        let _ = main.set_focus();
        let _ = commands::save_sidecar_window_state_patch(commands::SidecarWindowSettings {
            mode: Some("main".to_string()),
            ..Default::default()
        })
        .await;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_coordinates_are_brought_back_onto_the_current_screen() {
        let origin = PhysicalPosition::new(0, 0);
        let area = PhysicalSize::new(1920, 1040);
        assert_eq!(
            visible_position(
                PhysicalPosition::new(4000, 2000),
                PhysicalSize::new(72, 72),
                origin,
                area
            ),
            PhysicalPosition::new(1840, 960)
        );
        assert_eq!(
            visible_position(
                PhysicalPosition::new(-3000, -500),
                PhysicalSize::new(72, 72),
                origin,
                area
            ),
            PhysicalPosition::new(8, 8)
        );
    }
    #[test]
    fn high_dpi_uses_the_full_physical_bubble_size() {
        assert_eq!(
            visible_position(
                PhysicalPosition::new(1919, 1039),
                PhysicalSize::new(144, 144),
                PhysicalPosition::new(0, 0),
                PhysicalSize::new(1920, 1040)
            ),
            PhysicalPosition::new(1768, 888)
        );
    }
    #[test]
    fn monitors_left_of_the_primary_keep_negative_coordinates() {
        assert_eq!(
            visible_position(
                PhysicalPosition::new(-4000, 0),
                PhysicalSize::new(108, 108),
                PhysicalPosition::new(-1920, -200),
                PhysicalSize::new(1920, 1080)
            ),
            PhysicalPosition::new(-1912, 0)
        );
    }
}
