use ctor::ctor;

pub mod cap_api;
#[cfg(windows)]
pub mod dxgi;
#[cfg(windows)]
pub mod gdi;
#[cfg(windows)]
pub mod utils;
#[cfg(windows)]
pub mod wgc;

#[cfg(windows)]
#[ctor(unsafe)]
fn init_dpi_awareness() {
    println!("set_high_dpi");
    if let Err(e) = utils::set_high_dpi() {
        log::info!("set_high_dpi already applied: {}", e);
    }
}
