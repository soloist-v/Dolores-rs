use windows::Win32::Foundation::HWND;

pub enum CaptureMode {
    Window(String),
    WindowHandle(HWND),
    Monitor(usize),
    Primary,
}
