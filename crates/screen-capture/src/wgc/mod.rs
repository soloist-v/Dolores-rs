mod capture_async;
mod capture_sync;
mod cli;
mod display_info;
mod release;
mod utils;
mod window_info;

pub use capture_async::WgcCaptureAsync;
pub use capture_sync::WgcCaptureSync;
pub use cli::CaptureMode;
