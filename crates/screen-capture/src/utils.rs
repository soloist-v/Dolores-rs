use windows::Win32::UI::HiDpi::{SetProcessDpiAwareness, PROCESS_SYSTEM_DPI_AWARE};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SetProcessDPIAware, SM_CXSCREEN, SM_CYSCREEN,
};

use crate::cap_api::Rect;
pub fn screen_width() -> u32 {
    unsafe { GetSystemMetrics(SM_CXSCREEN) as _ }
}

pub fn screen_height() -> u32 {
    unsafe { GetSystemMetrics(SM_CYSCREEN) as _ }
}

pub fn set_high_dpi() -> windows::core::Result<()> {
    unsafe {
        SetProcessDpiAwareness(PROCESS_SYSTEM_DPI_AWARE)?;
        SetProcessDPIAware().ok()?;
    }
    Ok(())
}

#[inline]
pub fn rect_is_valid(rect: Rect, screen_width: u32, screen_height: u32) -> bool {
    if rect.is_empty() {
        return false;
    }

    let Some(right) = rect.left.checked_add(rect.width) else {
        return false;
    };
    let Some(bottom) = rect.top.checked_add(rect.height) else {
        return false;
    };

    right <= screen_width && bottom <= screen_height
}

#[inline]
pub fn check_rect(rect: Rect) -> Result<(), anyhow::Error> {
    let screen_width = screen_width();
    let screen_height = screen_height();
    if !rect_is_valid(rect, screen_width, screen_height) {
        return Err(anyhow::anyhow!(
            "illegal rect: left={}, top={}, width={}, height={}, screen_width={}, screen_height={}",
            rect.left,
            rect.top,
            rect.width,
            rect.height,
            screen_width,
            screen_height,
        ));
    }
    Ok(())
}

#[inline]
pub fn bgra_to_rgb(src: &[u8], dst: &mut [u8], width: usize, height: usize, row_pitch: usize) {
    let row_bytes = width * 3;
    for y in 0..height {
        let base = y * row_bytes;
        let raw_base = y * row_pitch;
        for x in 0..width {
            let s_i = raw_base + x * 4;
            let d_i = base + x * 3;
            dst[d_i + 0] = src[s_i + 2];
            dst[d_i + 1] = src[s_i + 1];
            dst[d_i + 2] = src[s_i + 0];
        }
    }
}
