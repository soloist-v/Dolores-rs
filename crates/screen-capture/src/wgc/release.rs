use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;

pub fn close_wgc_capture(
    device: &IDirect3DDevice,
    session: &GraphicsCaptureSession,
    frame_pool: &Direct3D11CaptureFramePool,
) {
    match device.Close() {
        Ok(_) => {}
        Err(e) => {
            log::error!("{e}");
        }
    };
    match session.Close() {
        Ok(_) => {}
        Err(e) => {
            log::error!("{e}");
        }
    };
    match frame_pool.Close() {
        Ok(_) => {}
        Err(e) => {
            log::error!("{e}");
        }
    };
}
