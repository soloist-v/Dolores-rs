//! Facade for observing and controlling the local computer.
//!
//! This crate intentionally composes lower-level crates:
//! - `screen-capture` for pixels
//! - `input-control` for keyboard and mouse input

use anyhow::{Context, Result, bail};
use image::ColorType;
use image::codecs::jpeg::JpegEncoder;
use input_control::{InputController, InputEvent, SendInputController};
use serde::{Deserialize, Serialize};

pub use input_control::{Key, MouseButton, MousePosition, ScrollAxis};

const DEFAULT_JPEG_QUALITY: u8 = 85;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureRect {
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenshotResult {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub format: &'static str,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct ComputerControl {
    input: SendInputController,
}

impl ComputerControl {
    pub fn new() -> Self {
        Self {
            input: SendInputController::new(),
        }
    }

    pub fn send_input_events(&self, events: &[InputEvent]) -> Result<()> {
        self.input
            .send_events(events)
            .map_err(|err| anyhow::anyhow!(err))
    }

    pub fn move_mouse(&self, position: MousePosition) -> Result<()> {
        self.input
            .move_mouse(position)
            .map_err(|err| anyhow::anyhow!(err))
    }

    pub fn click(&self, button: MouseButton) -> Result<()> {
        self.input.click(button).map_err(|err| anyhow::anyhow!(err))
    }

    pub fn modified_click(&self, modifiers: &[Key], button: MouseButton) -> Result<()> {
        self.input
            .modified_click(modifiers, button)
            .map_err(|err| anyhow::anyhow!(err))
    }

    pub fn type_text(&self, text: impl Into<String>) -> Result<()> {
        self.input
            .type_text(text)
            .map_err(|err| anyhow::anyhow!(err))
    }

    pub fn key_combo(&self, keys: &[Key]) -> Result<()> {
        self.input
            .key_combo(keys)
            .map_err(|err| anyhow::anyhow!(err))
    }

    pub fn scroll(&self, axis: ScrollAxis, delta: i32) -> Result<()> {
        self.input
            .scroll(axis, delta)
            .map_err(|err| anyhow::anyhow!(err))
    }

    pub fn screenshot_jpeg(&self, rect: Option<CaptureRect>) -> Result<ScreenshotResult> {
        screenshot_jpeg(rect)
    }
}

#[cfg(windows)]
pub fn screen_size() -> (u32, u32) {
    (
        screen_capture::utils::screen_width(),
        screen_capture::utils::screen_height(),
    )
}

#[cfg(not(windows))]
pub fn screen_size() -> (u32, u32) {
    (0, 0)
}

#[cfg(windows)]
pub fn screenshot_jpeg(rect: Option<CaptureRect>) -> Result<ScreenshotResult> {
    use screen_capture::cap_api::Cap;

    let (screen_width, screen_height) = screen_size();
    let rect = rect.unwrap_or(CaptureRect {
        left: 0,
        top: 0,
        width: screen_width,
        height: screen_height,
    });
    if rect.width == 0 || rect.height == 0 {
        bail!("screenshot rect must not be empty");
    }
    let capture_rect =
        screen_capture::cap_api::Rect::new(rect.left, rect.top, rect.width, rect.height);
    let mut capture = screen_capture::gdi::GDICapture::new(capture_rect)
        .context("failed to initialize GDI screen capture")?;
    let mut rgb = vec![0_u8; capture_rect.rgb_len()];
    capture
        .read_to(&mut rgb)
        .context("failed to read screen pixels")?;
    let bytes = encode_rgb_jpeg(rect.width, rect.height, &rgb, DEFAULT_JPEG_QUALITY)?;
    Ok(ScreenshotResult {
        bytes,
        width: rect.width,
        height: rect.height,
        format: "jpeg",
    })
}

#[cfg(not(windows))]
pub fn screenshot_jpeg(_rect: Option<CaptureRect>) -> Result<ScreenshotResult> {
    bail!("screen capture is only implemented on Windows")
}

fn encode_rgb_jpeg(width: u32, height: u32, rgb: &[u8], quality: u8) -> Result<Vec<u8>> {
    let expected = width as usize * height as usize * 3;
    if rgb.len() != expected {
        bail!(
            "RGB buffer size mismatch: expected {expected} bytes, got {}",
            rgb.len()
        );
    }
    let mut bytes = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut bytes, quality);
    encoder
        .encode(rgb, width, height, ColorType::Rgb8.into())
        .context("failed to encode screenshot as JPEG")?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_rgb_buffer_size() {
        let err = encode_rgb_jpeg(2, 2, &[0, 1, 2], DEFAULT_JPEG_QUALITY)
            .unwrap_err()
            .to_string();
        assert!(err.contains("RGB buffer size mismatch"));
    }
}
