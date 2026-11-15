use super::*;
use webview2_com::{
    CapturePreviewCompletedHandler,
    Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
};
use windows_webview::Win32::{
    Foundation::HGLOBAL,
    System::Com::{
        IStream, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
        StructuredStorage::CreateStreamOnHGlobal,
    },
};

pub(super) fn capture(
    view: PlatformWebview,
    _: tauri::LogicalSize<i32>,
    reply: Reply,
) -> Result<(), BrowserError> {
    // A private stream per request; no desktop capture, temporary file or clipboard.
    let stream =
        unsafe { CreateStreamOnHGlobal(HGLOBAL::default(), true) }.map_err(platform_error)?;
    let completed = stream.clone();
    let handler = CapturePreviewCompletedHandler::create(Box::new(move |status| {
        reply.finish(
            status
                .map_err(platform_error)
                .and_then(|_| read(&completed)),
        );
        Ok(())
    }));
    unsafe {
        view.controller()
            .CoreWebView2()
            .map_err(platform_error)?
            .CapturePreview(
                COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
                &stream,
                &handler,
            )
            .map_err(platform_error)
    }
}

fn read(stream: &IStream) -> CaptureResult {
    unsafe {
        let mut stat = STATSTG::default();
        stream
            .Stat(&mut stat, STATFLAG_NONAME)
            .map_err(platform_error)?;
        if stat.cbSize > SCREENSHOT_MAX_BYTES as u64 {
            return Err(too_large());
        }
        stream
            .Seek(0, STREAM_SEEK_SET, None)
            .map_err(platform_error)?;
        let mut bytes = vec![0; stat.cbSize as usize];
        let mut read = 0;
        stream
            .Read(
                bytes.as_mut_ptr().cast(),
                bytes.len() as u32,
                Some(&mut read),
            )
            .ok()
            .map_err(platform_error)?;
        if read as usize != bytes.len() {
            return Err(BrowserError::new(
                "screenshot_failed",
                "Incomplete WebView2 screenshot stream",
            ));
        }
        Ok(bytes)
    }
}
