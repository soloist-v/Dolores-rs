//! Paint the Linux bubble natively; WebKit only synchronizes application state.
use gtk::{
    cairo::{RectangleInt, Region},
    prelude::*,
};
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{AppHandle, LogicalSize, Manager, Runtime};

const SIZE: i32 = 72;
const INSET: i32 = 2; // Matches BubbleView's centered 68px button.

#[derive(Default)]
struct BubbleState {
    running: Arc<AtomicBool>,
}

pub(super) fn prepare<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    app.manage(BubbleState::default());
    if let Some(bubble) = app.get_webview_window(super::BUBBLE_WINDOW) {
        let window = bubble.gtk_window()?;
        window.set_app_paintable(true);
        // Only input is binary. Keep the visual surface rectangular ARGB so
        // Cairo's fractional edge alpha reaches the desktop compositor.
        let region = circle_region();
        window.input_shape_combine_region(Some(&region));
        let running = app.state::<BubbleState>().running.clone();
        let event_app = app.clone();
        let menu_window = bubble.clone();
        bubble.with_webview(move |webview| {
            let window = menu_window.gtk_window().expect("GTK bubble window");
            let inner = webview.inner();
            let parent = inner
                .parent()
                .expect("bubble WebView container")
                .downcast::<gtk::Container>()
                .expect("GTK bubble container");
            // Hidden WebKit continues processing state updates, but does not
            // paint the transparent window or receive native pointer events.
            inner.set_size_request(1, 1);
            inner.set_no_show_all(true);
            inner.hide();
            let area = gtk::DrawingArea::new();
            area.set_size_request(SIZE, SIZE);
            area.set_hexpand(true);
            area.set_vexpand(true);
            area.add_events(
                gtk::gdk::EventMask::BUTTON_PRESS_MASK
                    | gtk::gdk::EventMask::BUTTON_RELEASE_MASK
                    | gtk::gdk::EventMask::POINTER_MOTION_MASK
                    | gtk::gdk::EventMask::ENTER_NOTIFY_MASK
                    | gtk::gdk::EventMask::LEAVE_NOTIFY_MASK,
            );
            let icon = gtk::gdk_pixbuf::Pixbuf::from_read(std::io::Cursor::new(include_bytes!(
                "../icons/128x128.png"
            )))
            .expect("embedded bubble icon");
            let hovered = Rc::new(Cell::new(false));
            let draw_hover = hovered.clone();
            area.connect_draw(move |_, cr| {
                if let Err(error) = super::linux_bubble_render::paint(
                    cr,
                    Some(&icon),
                    running.load(Ordering::Relaxed),
                    draw_hover.get(),
                ) {
                    tracing::warn!(%error, "Failed to draw native bubble");
                }
                gtk::glib::Propagation::Stop
            });
            let enter_hover = hovered.clone();
            area.connect_enter_notify_event(move |area, _| {
                enter_hover.set(true);
                area.queue_draw();
                gtk::glib::Propagation::Stop
            });
            area.connect_leave_notify_event(move |area, _| {
                hovered.set(false);
                area.queue_draw();
                gtk::glib::Propagation::Stop
            });
            let press = Rc::new(Cell::new(None::<(f64, f64)>));
            let press_start = press.clone();
            area.connect_button_press_event(move |_, event| {
                if event.button() == 1 {
                    press_start.set(Some(event.root()));
                } else if event.button() == 3 {
                    let (x, y) = event.position();
                    if let Err(error) = super::show_bubble_menu(&menu_window, x, y) {
                        tracing::warn!(%error, "Failed to open bubble menu");
                    }
                }
                gtk::glib::Propagation::Stop
            });
            let move_start = press.clone();
            area.connect_motion_notify_event(move |_, event| {
                if let Some((x, y)) = move_start.get() {
                    let (current_x, current_y) = event.root();
                    if (current_x - x).hypot(current_y - y) > 4.0 {
                        move_start.set(None);
                        window.begin_move_drag(1, x as i32, y as i32, event.time());
                    }
                }
                gtk::glib::Propagation::Stop
            });
            area.connect_button_release_event(move |_, event| {
                if event.button() == 1 {
                    if let Some((x, y)) = press.take() {
                        let (current_x, current_y) = event.root();
                        if (current_x - x).hypot(current_y - y) <= 4.0 {
                            super::request_show_main_window(&event_app);
                        }
                    }
                }
                gtk::glib::Propagation::Stop
            });
            parent.add(&area);
            area.show();
        })?;
        bubble.set_size(LogicalSize::new(SIZE, SIZE))?;
    }
    Ok(())
}

pub(super) fn update<R: Runtime>(app: &AppHandle<R>, running: bool) -> tauri::Result<()> {
    if let Some(state) = app.try_state::<BubbleState>() {
        state.running.store(running, Ordering::Relaxed);
        if let Some(bubble) = app.get_webview_window(super::BUBBLE_WINDOW) {
            bubble.with_webview(|webview| {
                if let Some(window) = webview.inner().toplevel() {
                    window.queue_draw();
                }
            })?;
        }
    }
    Ok(())
}

fn circle_region() -> Region {
    let center = SIZE as f64 / 2.0;
    let radius = center - INSET as f64;
    let rows = (INSET..SIZE - INSET)
        .map(|y| {
            let dy = y as f64 + 0.5 - center;
            let half_width = (radius * radius - dy * dy).sqrt();
            let left = (center - half_width - 0.5).ceil() as i32;
            let right = (center + half_width - 0.5).floor() as i32;
            RectangleInt::new(left, y, right - left + 1, 1)
        })
        .collect::<Vec<_>>();
    Region::create_rectangles(&rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bubble_shape_keeps_center_and_excludes_square_corners() {
        let region = circle_region();
        assert!(region.contains_point(36, 36));
        assert!(region.contains_point(36, 2));
        assert!(region.contains_point(2, 36));
        for (x, y) in [(0, 0), (2, 2), (69, 2), (2, 69), (69, 69), (71, 71)] {
            assert!(!region.contains_point(x, y));
        }
    }

    #[test]
    fn bubble_shape_is_symmetric_and_matches_button_bounds() {
        let region = circle_region();
        let pixels = (0..SIZE)
            .flat_map(|y| (0..SIZE).map(move |x| (x, y)))
            .filter(|&(x, y)| region.contains_point(x, y))
            .collect::<Vec<_>>();
        assert_eq!(
            (
                pixels.iter().map(|p| p.0).min(),
                pixels.iter().map(|p| p.1).min(),
                pixels.iter().map(|p| p.0).max(),
                pixels.iter().map(|p| p.1).max(),
            ),
            (Some(2), Some(2), Some(69), Some(69))
        );
        for y in 0..SIZE {
            for x in 0..SIZE {
                assert_eq!(
                    region.contains_point(x, y),
                    region.contains_point(SIZE - 1 - x, y)
                );
                assert_eq!(
                    region.contains_point(x, y),
                    region.contains_point(x, SIZE - 1 - y)
                );
            }
        }
    }
}
