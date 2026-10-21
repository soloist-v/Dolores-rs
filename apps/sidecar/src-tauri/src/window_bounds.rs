//! Persist inner physical dimensions and outer physical positions consistently.
use crate::commands::{self, SidecarWindowBounds, SidecarWindowSettings, SidecarWindowSizeKind};
use tauri::{PhysicalPosition, PhysicalSize, Runtime, WebviewWindow};

pub(crate) fn capture<R: Runtime>(
    window: &WebviewWindow<R>,
) -> Result<SidecarWindowBounds, String> {
    let position = window.outer_position().map_err(|error| error.to_string())?;
    let size = window.inner_size().map_err(|error| error.to_string())?;
    Ok(SidecarWindowBounds {
        x: position.x,
        y: position.y,
        width: size.width,
        height: size.height,
        size_kind: SidecarWindowSizeKind::Inner,
    })
}

fn normalize_legacy_bounds(
    mut bounds: SidecarWindowBounds,
    outer: PhysicalSize<u32>,
    inner: PhysicalSize<u32>,
) -> SidecarWindowBounds {
    if bounds.size_kind == SidecarWindowSizeKind::Outer {
        bounds.width = bounds
            .width
            .saturating_sub(outer.width.saturating_sub(inner.width))
            .max(1);
        bounds.height = bounds
            .height
            .saturating_sub(outer.height.saturating_sub(inner.height))
            .max(1);
        bounds.size_kind = SidecarWindowSizeKind::Inner;
    }
    bounds
}

pub(crate) async fn restore<R: Runtime>(
    window: &WebviewWindow<R>,
    mut bounds: SidecarWindowBounds,
) -> Result<SidecarWindowBounds, String> {
    let desired = PhysicalPosition::new(bounds.x, bounds.y);
    let monitor = window
        .monitor_from_point(bounds.x as f64, bounds.y as f64)
        .map_err(|error| error.to_string())?
        .or(window
            .current_monitor()
            .map_err(|error| error.to_string())?)
        .or(window
            .primary_monitor()
            .map_err(|error| error.to_string())?);
    let preliminary_position = if let Some(monitor) = monitor.as_ref() {
        let area = monitor.work_area();
        crate::bubble_window::visible_position(
            desired,
            PhysicalSize::new(bounds.width, bounds.height),
            area.position,
            area.size,
        )
    } else {
        desired
    };
    // Move first: frame offsets and logical scaling depend on the target monitor.
    window
        .set_position(preliminary_position)
        .map_err(|error| error.to_string())?;
    if bounds.size_kind == SidecarWindowSizeKind::Outer {
        bounds = normalize_legacy_bounds(
            bounds,
            window.outer_size().map_err(|error| error.to_string())?,
            window.inner_size().map_err(|error| error.to_string())?,
        );
        // Persist the marker before resizing, so a reload cannot migrate twice.
        commands::save_sidecar_window_state_patch(SidecarWindowSettings {
            main: Some(bounds.clone()),
            ..Default::default()
        })
        .await
        .map_err(|error| error.to_string())?;
    }
    window
        .set_size(PhysicalSize::new(bounds.width, bounds.height))
        .map_err(|error| error.to_string())?;
    let position = if let Some(monitor) = monitor {
        let area = monitor.work_area();
        crate::bubble_window::visible_position(
            desired,
            window.outer_size().map_err(|error| error.to_string())?,
            area.position,
            area.size,
        )
    } else {
        desired
    };
    window
        .set_position(position)
        .map_err(|error| error.to_string())?;
    bounds.x = position.x;
    bounds.y = position.y;
    Ok(bounds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn legacy_bounds(width: u32, height: u32) -> SidecarWindowBounds {
        serde_json::from_value(json!({ "x": -900, "y": 80, "width": width, "height": height }))
            .unwrap()
    }

    #[test]
    fn legacy_outer_dimensions_are_converted_once_at_each_dpi() {
        for frame in [
            PhysicalSize::new(16, 8),
            PhysicalSize::new(24, 12),
            PhysicalSize::new(0, 0),
        ] {
            let inner = PhysicalSize::new(600, 900);
            let outer = PhysicalSize::new(inner.width + frame.width, inner.height + frame.height);
            let mut saved = legacy_bounds(outer.width, outer.height);
            assert_eq!(saved.size_kind, SidecarWindowSizeKind::Outer);
            // Repeated restores and JSON round-trips must keep the client area stable.
            for _ in 0..20 {
                saved = normalize_legacy_bounds(saved, outer, inner);
                assert_eq!((saved.width, saved.height), (600, 900));
                assert_eq!((saved.x, saved.y), (-900, 80));
                let json = serde_json::to_value(&saved).unwrap();
                assert_eq!(json["sizeKind"], "inner");
                saved = serde_json::from_value(json).unwrap();
            }
        }
    }

    #[test]
    fn marked_inner_dimensions_do_not_shrink_when_the_frame_changes() {
        let mut saved = legacy_bounds(600, 900);
        saved.size_kind = SidecarWindowSizeKind::Inner;
        let normalized = normalize_legacy_bounds(
            saved,
            PhysicalSize::new(632, 916),
            PhysicalSize::new(600, 900),
        );
        assert_eq!((normalized.width, normalized.height), (600, 900));
    }

    #[test]
    fn invalid_legacy_sizes_and_inverted_metrics_cannot_underflow() {
        let normalized = normalize_legacy_bounds(
            legacy_bounds(0, 4),
            PhysicalSize::new(40, 24),
            PhysicalSize::new(24, 16),
        );
        assert_eq!((normalized.width, normalized.height), (1, 1));
        let normalized = normalize_legacy_bounds(
            legacy_bounds(600, 900),
            PhysicalSize::new(600, 900),
            PhysicalSize::new(620, 920),
        );
        assert_eq!((normalized.width, normalized.height), (600, 900));
    }
}
