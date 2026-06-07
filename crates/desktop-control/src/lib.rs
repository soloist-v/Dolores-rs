//! Structured desktop inspection and control primitives.
//!
//! `computer-control` works at the pixel and input-event layer. This crate works
//! at the desktop semantics layer: windows, accessibility controls, names,
//! roles, bounds, and focusable targets.

mod model;
mod platform;

pub use model::*;

use anyhow::Result;

#[derive(Debug, Default, Clone, Copy)]
pub struct DesktopControl;

impl DesktopControl {
    pub fn new() -> Self {
        Self
    }

    pub fn list_windows(&self) -> Result<Vec<WindowInfo>> {
        platform::list_windows()
    }

    pub fn foreground_window(&self) -> Result<Option<WindowInfo>> {
        platform::foreground_window()
    }

    pub fn control_tree(&self, window_id: WindowId, options: TreeOptions) -> Result<ControlNode> {
        platform::control_tree(window_id, options)
    }

    pub fn control_at_point(&self, point: Point) -> Result<ControlNode> {
        platform::control_at_point(point)
    }

    pub fn focus_control_at_point(&self, point: Point) -> Result<ActionResult> {
        platform::focus_control_at_point(point)
    }

    pub fn click_point(&self, point: Point) -> Result<ActionResult> {
        platform::click_point(point)
    }

    pub fn click_rect_center(&self, rect: Rect) -> Result<ActionResult> {
        self.click_point(rect.center())
    }
}
