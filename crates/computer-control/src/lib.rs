//! Facade for observing and controlling the local computer.
//!
//! This crate intentionally composes lower-level crates:
//! - `screen-capture` for pixels
//! - `input-control` for keyboard and mouse input

use anyhow::{Context, Result, anyhow, bail};
use image::ColorType;
use image::codecs::jpeg::JpegEncoder;
use input_control::{InputController, InputEvent, SendInputController};
use serde::{Deserialize, Serialize};

pub use input_control::{Key, MouseButton, MousePosition, ScrollAxis};

const DEFAULT_JPEG_QUALITY: u8 = 85;
const DEFAULT_DXGI_TIMEOUT_MS: u64 = 15_000;
const DXGI_INITIAL_WARMUP_FRAMES: usize = 2;
const CURSOR_ICON_SCALE: i32 = 2;
const CURSOR_HOTSPOT_RADIUS: i32 = 3;
const CURSOR_ICON_MASK: &[&str] = &[
    "#...............",
    "##..............",
    "#.#.............",
    "#..#............",
    "#...#...........",
    "#....#..........",
    "#.....#.........",
    "#......#........",
    "#.......#.......",
    "#........#......",
    "#.........#.....",
    "#......#####....",
    "#...#..#........",
    "#..#.#..#.......",
    "#.#..#..#.......",
    "##....#..#......",
    "#.....#..#......",
    "......#..#......",
    ".......##.......",
];

#[cfg(windows)]
static DXGI_CAPTURE: std::sync::OnceLock<
    std::sync::Mutex<Option<Box<dyn screen_capture::cap_api::Cap + Send>>>,
> = std::sync::OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureRect {
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CursorPosition {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenshotResult {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub format: &'static str,
    pub mouse_position: Option<CursorPosition>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenshotOptions {
    pub show_cursor_marker: bool,
}

impl Default for ScreenshotOptions {
    fn default() -> Self {
        Self {
            show_cursor_marker: true,
        }
    }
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

    pub fn double_click(&self, button: MouseButton) -> Result<()> {
        self.input
            .double_click(button)
            .map_err(|err| anyhow::anyhow!(err))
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

    pub fn screenshot_jpeg_with_options(
        &self,
        rect: Option<CaptureRect>,
        options: ScreenshotOptions,
    ) -> Result<ScreenshotResult> {
        screenshot_jpeg_with_options(rect, options)
    }

    pub fn cursor_position(&self) -> Result<CursorPosition> {
        cursor_position()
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
pub fn cursor_position() -> Result<CursorPosition> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point) }
        .ok()
        .context("failed to query cursor position")?;
    Ok(CursorPosition {
        x: point.x,
        y: point.y,
    })
}

#[cfg(not(windows))]
pub fn cursor_position() -> Result<CursorPosition> {
    bail!("cursor position is only implemented on Windows")
}

#[cfg(windows)]
pub fn screenshot_jpeg(rect: Option<CaptureRect>) -> Result<ScreenshotResult> {
    screenshot_jpeg_with_options(rect, ScreenshotOptions::default())
}

#[cfg(windows)]
pub fn screenshot_jpeg_with_options(
    rect: Option<CaptureRect>,
    options: ScreenshotOptions,
) -> Result<ScreenshotResult> {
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
    let mut rgb = match capture_rgb_dxgi(capture_rect) {
        Ok(rgb) => rgb,
        Err(dxgi_error) => capture_rgb_gdi(capture_rect).with_context(|| {
            format!("DXGI capture failed ({dxgi_error}); GDI fallback also failed")
        })?,
    };
    let mouse_position = cursor_position().ok();
    if options.show_cursor_marker {
        if let Some(position) = mouse_position {
            draw_cursor_marker(&mut rgb, rect.width, rect.height, &rect, position)?;
        }
    }
    let bytes = encode_rgb_jpeg(rect.width, rect.height, &rgb, DEFAULT_JPEG_QUALITY)?;
    Ok(ScreenshotResult {
        bytes,
        width: rect.width,
        height: rect.height,
        format: "jpeg",
        mouse_position,
    })
}

#[cfg(windows)]
fn capture_rgb_dxgi(capture_rect: screen_capture::cap_api::Rect) -> Result<Vec<u8>> {
    let cache = DXGI_CAPTURE.get_or_init(|| std::sync::Mutex::new(None));
    let mut capture = cache
        .lock()
        .map_err(|_| anyhow!("DXGI capture cache lock poisoned"))?;

    let warmup_frames = if capture.is_none() {
        DXGI_INITIAL_WARMUP_FRAMES
    } else {
        0
    };
    if capture.is_none() {
        *capture = Some(new_dxgi_capture(capture_rect)?);
    }

    let first_error = match read_rgb_from_dxgi_capture(
        capture.as_mut().unwrap().as_mut(),
        capture_rect,
        warmup_frames,
    ) {
        Ok(rgb) => return Ok(rgb),
        Err(error) => {
            *capture = None;
            error
        }
    };

    let mut fresh_capture = new_dxgi_capture(capture_rect).with_context(|| {
        format!("failed to reinitialize DXGI after cached capture failed: {first_error}")
    })?;
    let rgb = read_rgb_from_dxgi_capture(
        fresh_capture.as_mut(),
        capture_rect,
        DXGI_INITIAL_WARMUP_FRAMES,
    )
    .with_context(|| {
        format!("reinitialized DXGI capture failed after cached capture failed: {first_error}")
    })?;
    *capture = Some(fresh_capture);
    Ok(rgb)
}

#[cfg(windows)]
fn new_dxgi_capture(
    capture_rect: screen_capture::cap_api::Rect,
) -> Result<Box<dyn screen_capture::cap_api::Cap + Send>> {
    let capture = screen_capture::dxgi::DxgiCapture::new(
        capture_rect,
        std::time::Duration::from_millis(DEFAULT_DXGI_TIMEOUT_MS),
    )
    .context("failed to initialize DXGI screen capture")?;
    Ok(Box::new(capture))
}

#[cfg(windows)]
fn read_rgb_from_dxgi_capture(
    capture: &mut dyn screen_capture::cap_api::Cap,
    capture_rect: screen_capture::cap_api::Rect,
    warmup_frames: usize,
) -> Result<Vec<u8>> {
    capture
        .set_rect(capture_rect)
        .context("failed to set DXGI capture rectangle")?;
    for _ in 0..warmup_frames {
        let _ =
            read_rgb_frame(capture, capture_rect).context("failed to read DXGI warm-up frame")?;
    }
    read_rgb_frame(capture, capture_rect)
}

#[cfg(windows)]
fn read_rgb_frame(
    capture: &mut dyn screen_capture::cap_api::Cap,
    capture_rect: screen_capture::cap_api::Rect,
) -> Result<Vec<u8>> {
    let mut rgb = vec![0_u8; capture_rect.rgb_len()];
    capture
        .read_to(&mut rgb)
        .context("failed to read screen pixels through DXGI")?;
    Ok(rgb)
}

#[cfg(windows)]
fn capture_rgb_gdi(capture_rect: screen_capture::cap_api::Rect) -> Result<Vec<u8>> {
    use screen_capture::cap_api::Cap;

    let mut capture = screen_capture::gdi::GDICapture::new(capture_rect)
        .context("failed to initialize GDI screen capture")?;
    let mut rgb = vec![0_u8; capture_rect.rgb_len()];
    capture
        .read_to(&mut rgb)
        .context("failed to read screen pixels through GDI")?;
    Ok(rgb)
}

#[cfg(not(windows))]
pub fn screenshot_jpeg(_rect: Option<CaptureRect>) -> Result<ScreenshotResult> {
    bail!("screen capture is only implemented on Windows")
}

#[cfg(not(windows))]
pub fn screenshot_jpeg_with_options(
    _rect: Option<CaptureRect>,
    _options: ScreenshotOptions,
) -> Result<ScreenshotResult> {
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

fn draw_cursor_marker(
    rgb: &mut [u8],
    width: u32,
    height: u32,
    rect: &CaptureRect,
    cursor: CursorPosition,
) -> Result<()> {
    let expected = width as usize * height as usize * 3;
    if rgb.len() != expected {
        bail!(
            "RGB buffer size mismatch: expected {expected} bytes, got {}",
            rgb.len()
        );
    }

    let local_x = cursor.x - rect.left as i32;
    let local_y = cursor.y - rect.top as i32;
    if local_x < 0 || local_y < 0 || local_x >= width as i32 || local_y >= height as i32 {
        return Ok(());
    }

    draw_cursor_icon(rgb, width, height, local_x, local_y);
    Ok(())
}

fn draw_cursor_icon(rgb: &mut [u8], width: u32, height: u32, x: i32, y: i32) {
    let mut fill_points = Vec::new();
    for (row, mask_row) in CURSOR_ICON_MASK.iter().enumerate() {
        for (col, ch) in mask_row.chars().enumerate() {
            if ch == '#' {
                for sy in 0..CURSOR_ICON_SCALE {
                    for sx in 0..CURSOR_ICON_SCALE {
                        fill_points.push((
                            x + col as i32 * CURSOR_ICON_SCALE + sx,
                            y + row as i32 * CURSOR_ICON_SCALE + sy,
                        ));
                    }
                }
            }
        }
    }

    for &(px, py) in &fill_points {
        for oy in -1..=1 {
            for ox in -1..=1 {
                set_rgb_pixel(rgb, width, height, px + ox, py + oy, [0, 0, 0]);
            }
        }
    }
    for &(px, py) in &fill_points {
        set_rgb_pixel(rgb, width, height, px, py, [255, 255, 255]);
    }
    for dy in -CURSOR_HOTSPOT_RADIUS..=CURSOR_HOTSPOT_RADIUS {
        for dx in -CURSOR_HOTSPOT_RADIUS..=CURSOR_HOTSPOT_RADIUS {
            if dx * dx + dy * dy <= CURSOR_HOTSPOT_RADIUS * CURSOR_HOTSPOT_RADIUS {
                set_rgb_pixel(rgb, width, height, x + dx, y + dy, [255, 32, 32]);
            }
        }
    }
}

fn set_rgb_pixel(rgb: &mut [u8], width: u32, height: u32, x: i32, y: i32, color: [u8; 3]) {
    if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
        return;
    }
    let idx = ((y as u32 * width + x as u32) * 3) as usize;
    rgb[idx..idx + 3].copy_from_slice(&color);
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

    #[test]
    fn draws_cursor_marker_inside_capture_rect() {
        let rect = CaptureRect {
            left: 10,
            top: 20,
            width: 32,
            height: 32,
        };
        let mut rgb = vec![0_u8; rect.width as usize * rect.height as usize * 3];
        draw_cursor_marker(
            &mut rgb,
            rect.width,
            rect.height,
            &rect,
            CursorPosition { x: 20, y: 30 },
        )
        .unwrap();
        assert!(rgb.iter().any(|value| *value != 0));
    }

    #[test]
    fn cursor_marker_outside_capture_rect_is_noop() {
        let rect = CaptureRect {
            left: 10,
            top: 20,
            width: 32,
            height: 32,
        };
        let mut rgb = vec![0_u8; rect.width as usize * rect.height as usize * 3];
        draw_cursor_marker(
            &mut rgb,
            rect.width,
            rect.height,
            &rect,
            CursorPosition { x: 0, y: 0 },
        )
        .unwrap();
        assert!(rgb.iter().all(|value| *value == 0));
    }
}
