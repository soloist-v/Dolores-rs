use anyhow::bail;
use computer_control::{MouseButton, ScrollAxis};

pub(super) fn mouse_button(value: Option<&str>) -> anyhow::Result<MouseButton> {
    match super::utils::normalize_name(value.unwrap_or("left")).as_str() {
        "left" => Ok(MouseButton::Left),
        "right" => Ok(MouseButton::Right),
        "middle" => Ok(MouseButton::Middle),
        "x1" => Ok(MouseButton::X1),
        "x2" => Ok(MouseButton::X2),
        other => bail!("unknown mouse button: {other}"),
    }
}

pub(super) fn scroll_axis(value: Option<&str>) -> anyhow::Result<ScrollAxis> {
    match super::utils::normalize_name(value.unwrap_or("vertical")).as_str() {
        "vertical" | "v" => Ok(ScrollAxis::Vertical),
        "horizontal" | "h" => Ok(ScrollAxis::Horizontal),
        other => bail!("unknown scroll axis: {other}"),
    }
}
