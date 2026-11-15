use super::*;
use block2::RcBlock;
use objc2::{MainThreadMarker, runtime::AnyObject};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
use objc2_foundation::{NSDictionary, NSError};
use objc2_web_kit::{WKSnapshotConfiguration, WKWebView};

pub(super) fn capture(
    view: PlatformWebview,
    _: tauri::LogicalSize<i32>,
    reply: Reply,
) -> Result<(), BrowserError> {
    let main = MainThreadMarker::new().expect("Tauri with_webview runs on the UI thread");
    // Tauri owns this WKWebView. Native handles stay on the UI thread; WebKit
    // retains the completion until capture finishes, including teardown errors.
    let webview: &WKWebView = unsafe { &*view.inner().cast() };
    let config = unsafe { WKSnapshotConfiguration::new(main) };
    // Hidden windows have no screen update to wait for. Snapshot the renderer.
    unsafe { config.setAfterScreenUpdates(false) };
    let completion = RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
        let result = (|| {
            if let Some(error) = unsafe { error.as_ref() } {
                return Err(platform_error(error));
            }
            let image = unsafe { image.as_ref() }
                .ok_or_else(|| platform_error("WKWebView returned no screenshot"))?;
            let tiff = image
                .TIFFRepresentation()
                .ok_or_else(|| platform_error("Could not encode WKWebView snapshot"))?;
            let bitmap = NSBitmapImageRep::imageRepWithData(&tiff)
                .ok_or_else(|| platform_error("Invalid WKWebView bitmap"))?;
            let properties = NSDictionary::<_, AnyObject>::new();
            let png = unsafe {
                bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &properties)
            }
            .ok_or_else(|| platform_error("Could not encode screenshot PNG"))?;
            if png.len() > SCREENSHOT_MAX_BYTES {
                return Err(too_large());
            }
            Ok(png.to_vec())
        })();
        reply.finish(result);
    });
    unsafe { webview.takeSnapshotWithConfiguration_completionHandler(Some(&config), &completion) };
    Ok(())
}
