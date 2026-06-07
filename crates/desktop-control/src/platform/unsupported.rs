use anyhow::{Result, bail};

use crate::{ActionResult, ControlNode, Point, TreeOptions, WindowId, WindowInfo};

pub fn list_windows() -> Result<Vec<WindowInfo>> {
    bail!("desktop control is only implemented on Windows")
}

pub fn foreground_window() -> Result<Option<WindowInfo>> {
    bail!("desktop control is only implemented on Windows")
}

pub fn control_tree(_window_id: WindowId, _options: TreeOptions) -> Result<ControlNode> {
    bail!("desktop control is only implemented on Windows")
}

pub fn control_at_point(_point: Point) -> Result<ControlNode> {
    bail!("desktop control is only implemented on Windows")
}

pub fn focus_control_at_point(_point: Point) -> Result<ActionResult> {
    bail!("desktop control is only implemented on Windows")
}

pub fn click_point(_point: Point) -> Result<ActionResult> {
    bail!("desktop control is only implemented on Windows")
}
