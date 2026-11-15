//! Capture only the page surface, including while its native window is hidden.
//! Platform handles and callbacks never leave the UI thread.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

use super::window::platform_error;
use base64::Engine;
use dolores_browser::{BrowserError, SCREENSHOT_MAX_BYTES, SCREENSHOT_MAX_PIXELS};
use serde_json::{Value, json};
use std::{
    io::Cursor,
    sync::{Arc, Mutex},
};
use tauri::{Webview, webview::PlatformWebview};
use tokio::sync::oneshot;

type CaptureResult = Result<Vec<u8>, BrowserError>;
/// A completion can be called by the native callback or by synchronous failure.
/// Taking the sender also makes repeated platform callbacks harmless.
#[derive(Clone)]
struct Reply(Arc<Mutex<Option<oneshot::Sender<CaptureResult>>>>);
impl Reply {
    fn finish(&self, result: CaptureResult) {
        if let Some(send) = self.0.lock().unwrap().take() {
            let _ = send.send(result);
        }
    }
    fn abandoned(&self) -> bool {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .is_none_or(oneshot::Sender::is_closed)
    }
}

pub(super) fn start(
    view: &Webview,
    fallback: tauri::PhysicalSize<u32>,
) -> Result<oneshot::Receiver<CaptureResult>, BrowserError> {
    let size = view.size().map_err(platform_error)?;
    let size = if size.width > 1 && size.height > 1 {
        size
    } else {
        fallback
    };
    check_size(size.width, size.height)?;
    let logical = size.to_logical::<i32>(view.window().scale_factor().map_err(platform_error)?);
    let (send, receive) = oneshot::channel();
    let reply = Reply(Arc::new(Mutex::new(Some(send))));
    view.with_webview(move |native| {
        if !reply.abandoned() {
            if let Err(error) = capture(native, logical, reply.clone()) {
                reply.finish(Err(error));
            }
        }
    })
    .map_err(platform_error)?;
    Ok(receive)
}

fn check_size(width: u32, height: u32) -> Result<(), BrowserError> {
    if width == 0 || height == 0 {
        return Err(BrowserError::new(
            "screenshot_failed",
            "The page has no drawable viewport",
        ));
    }
    if u64::from(width) * u64::from(height) > SCREENSHOT_MAX_PIXELS {
        return Err(BrowserError::new(
            "result_too_large",
            "Screenshot exceeds 16 million pixels; reduce the browser window size",
        ));
    }
    Ok(())
}

pub(super) fn encode(bytes: Vec<u8>, mut info: Value) -> Result<Value, BrowserError> {
    if bytes.len() > SCREENSHOT_MAX_BYTES {
        return Err(too_large());
    }
    let (width, height) =
        image::ImageReader::with_format(Cursor::new(&bytes), image::ImageFormat::Png)
            .into_dimensions()
            .map_err(platform_error)?;
    check_size(width, height)?;
    info["mimeType"] = json!("image/png");
    info["width"] = json!(width);
    info["height"] = json!(height);
    info["fullPage"] = json!(false);
    info["source"] = json!("webview");
    info["data"] = json!(base64::engine::general_purpose::STANDARD.encode(bytes));
    Ok(info)
}

fn too_large() -> BrowserError {
    BrowserError::new(
        "result_too_large",
        "Screenshot PNG exceeds 8 MiB; reduce the browser window size",
    )
}

#[cfg(target_os = "linux")]
use linux::capture;
#[cfg(target_os = "macos")]
use macos::capture;
#[cfg(windows)]
use windows::capture;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn capture(_: PlatformWebview, _: tauri::LogicalSize<i32>, _: Reply) -> Result<(), BrowserError> {
    Err(BrowserError::unsupported(
        "Native screenshots are available on Linux, Windows and macOS",
    ))
}
