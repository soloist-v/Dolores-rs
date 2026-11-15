use super::*;
use gtk::prelude::*;
use std::io::{self, Write};
use webkit2gtk::{SnapshotOptions, SnapshotRegion, WebViewExt};

pub(super) fn capture(
    view: PlatformWebview,
    size: tauri::LogicalSize<i32>,
    reply: Reply,
) -> Result<(), BrowserError> {
    let view = view.inner();
    if let Some(top) = view.toplevel() {
        top.realize();
    }
    view.realize();
    let visible = view.is_visible();
    // GTK skips allocation on hidden widgets. Show/allocate/restore within this
    // single UI callback, before any frame or input event can be dispatched.
    view.show();
    view.size_allocate(&gtk::Allocation::new(0, 0, size.width, size.height));
    if !visible {
        view.hide();
    }
    view.snapshot(
        SnapshotRegion::Visible,
        SnapshotOptions::NONE,
        None::<&webkit2gtk::gio::Cancellable>,
        move |result| {
            let result = result.map_err(platform_error).and_then(|surface| {
                let mut png = PngBuffer(Vec::new());
                surface.write_to_png(&mut png).map_err(platform_error)?;
                Ok(png.0)
            });
            reply.finish(result);
        },
    );
    Ok(())
}

/// Bound the compressed output while cairo writes, rather than after allocation.
struct PngBuffer(Vec<u8>);
impl Write for PngBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.0.len().saturating_add(bytes.len()) > SCREENSHOT_MAX_BYTES {
            return Err(io::Error::other("Screenshot PNG exceeds 8 MiB"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
