use crate::{
    InputControlError, InputController, InputEvent, Key, MouseButton, MousePosition, Result,
    ScrollAxis,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN,
    MOUSEEVENTF_XUP, MOUSEINPUT, SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

const WHEEL_DELTA: i32 = 120;
const XBUTTON1: u32 = 0x0001;
const XBUTTON2: u32 = 0x0002;

#[derive(Debug, Default, Clone, Copy)]
pub struct SendInputController;

impl SendInputController {
    pub fn new() -> Self {
        Self
    }
}

impl InputController for SendInputController {
    fn send_events(&self, events: &[InputEvent]) -> Result<()> {
        if events.is_empty() {
            return Ok(());
        }
        let mut inputs = Vec::new();
        for event in events {
            if let InputEvent::Sleep(duration) = event {
                send_inputs(&inputs)?;
                inputs.clear();
                std::thread::sleep(*duration);
                continue;
            }
            append_event_inputs(event, &mut inputs)?;
        }
        send_inputs(&inputs)
    }
}

fn append_event_inputs(event: &InputEvent, inputs: &mut Vec<INPUT>) -> Result<()> {
    match event {
        InputEvent::KeyDown(key) => inputs.push(key_input(*key, false)),
        InputEvent::KeyUp(key) => inputs.push(key_input(*key, true)),
        InputEvent::Text(text) => {
            for unit in text.encode_utf16() {
                inputs.push(unicode_input(unit, false));
                inputs.push(unicode_input(unit, true));
            }
        }
        InputEvent::MouseMove(position) => inputs.push(mouse_move_input(*position)?),
        InputEvent::MouseButtonDown(button) => {
            let (flags, data) = mouse_button_flags(*button, false);
            inputs.push(mouse_input(0, 0, data, flags));
        }
        InputEvent::MouseButtonUp(button) => {
            let (flags, data) = mouse_button_flags(*button, true);
            inputs.push(mouse_input(0, 0, data, flags));
        }
        InputEvent::MouseWheel { axis, delta } => {
            let flags = match axis {
                ScrollAxis::Vertical => MOUSEEVENTF_WHEEL,
                ScrollAxis::Horizontal => MOUSEEVENTF_HWHEEL,
            };
            inputs.push(mouse_input(0, 0, (*delta * WHEEL_DELTA) as u32, flags));
        }
        InputEvent::Sleep(_) => {}
    }
    Ok(())
}

fn send_inputs(inputs: &[INPUT]) -> Result<()> {
    let sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) } as usize;
    if sent == inputs.len() {
        Ok(())
    } else if sent == 0 {
        Err(InputControlError::OsRejected)
    } else {
        Err(InputControlError::PartialSend {
            requested: inputs.len(),
            sent,
        })
    }
}

fn key_input(key: Key, key_up: bool) -> INPUT {
    let w_vk = virtual_key_for_key(key);
    let mut flags = Default::default();
    if key_up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: w_vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn virtual_key_for_key(key: Key) -> VIRTUAL_KEY {
    VIRTUAL_KEY(match key {
        Key::A => 0x41,
        Key::B => 0x42,
        Key::C => 0x43,
        Key::D => 0x44,
        Key::E => 0x45,
        Key::F => 0x46,
        Key::G => 0x47,
        Key::H => 0x48,
        Key::I => 0x49,
        Key::J => 0x4A,
        Key::K => 0x4B,
        Key::L => 0x4C,
        Key::M => 0x4D,
        Key::N => 0x4E,
        Key::O => 0x4F,
        Key::P => 0x50,
        Key::Q => 0x51,
        Key::R => 0x52,
        Key::S => 0x53,
        Key::T => 0x54,
        Key::U => 0x55,
        Key::V => 0x56,
        Key::W => 0x57,
        Key::X => 0x58,
        Key::Y => 0x59,
        Key::Z => 0x5A,
        Key::Digit0 => 0x30,
        Key::Digit1 => 0x31,
        Key::Digit2 => 0x32,
        Key::Digit3 => 0x33,
        Key::Digit4 => 0x34,
        Key::Digit5 => 0x35,
        Key::Digit6 => 0x36,
        Key::Digit7 => 0x37,
        Key::Digit8 => 0x38,
        Key::Digit9 => 0x39,
        Key::Escape => 0x1B,
        Key::Tab => 0x09,
        Key::CapsLock => 0x14,
        Key::Shift => 0x10,
        Key::LeftShift => 0xA0,
        Key::RightShift => 0xA1,
        Key::Control => 0x11,
        Key::LeftControl => 0xA2,
        Key::RightControl => 0xA3,
        Key::Alt => 0x12,
        Key::LeftAlt => 0xA4,
        Key::RightAlt => 0xA5,
        Key::Meta => 0x5B,
        Key::LeftMeta => 0x5B,
        Key::RightMeta => 0x5C,
        Key::Space => 0x20,
        Key::Enter => 0x0D,
        Key::Backspace => 0x08,
        Key::Insert => 0x2D,
        Key::Delete => 0x2E,
        Key::Home => 0x24,
        Key::End => 0x23,
        Key::PageUp => 0x21,
        Key::PageDown => 0x22,
        Key::ArrowUp => 0x26,
        Key::ArrowDown => 0x28,
        Key::ArrowLeft => 0x25,
        Key::ArrowRight => 0x27,
        Key::PrintScreen => 0x2C,
        Key::ScrollLock => 0x91,
        Key::Pause => 0x13,
        Key::NumLock => 0x90,
        Key::F1 => 0x70,
        Key::F2 => 0x71,
        Key::F3 => 0x72,
        Key::F4 => 0x73,
        Key::F5 => 0x74,
        Key::F6 => 0x75,
        Key::F7 => 0x76,
        Key::F8 => 0x77,
        Key::F9 => 0x78,
        Key::F10 => 0x79,
        Key::F11 => 0x7A,
        Key::F12 => 0x7B,
        Key::F13 => 0x7C,
        Key::F14 => 0x7D,
        Key::F15 => 0x7E,
        Key::F16 => 0x7F,
        Key::F17 => 0x80,
        Key::F18 => 0x81,
        Key::F19 => 0x82,
        Key::F20 => 0x83,
        Key::F21 => 0x84,
        Key::F22 => 0x85,
        Key::F23 => 0x86,
        Key::F24 => 0x87,
        Key::Numpad0 => 0x60,
        Key::Numpad1 => 0x61,
        Key::Numpad2 => 0x62,
        Key::Numpad3 => 0x63,
        Key::Numpad4 => 0x64,
        Key::Numpad5 => 0x65,
        Key::Numpad6 => 0x66,
        Key::Numpad7 => 0x67,
        Key::Numpad8 => 0x68,
        Key::Numpad9 => 0x69,
        Key::NumpadAdd => 0x6B,
        Key::NumpadSubtract => 0x6D,
        Key::NumpadMultiply => 0x6A,
        Key::NumpadDivide => 0x6F,
        Key::NumpadDecimal => 0x6E,
        Key::NumpadEnter => 0x0D,
        Key::Minus => 0xBD,
        Key::Equal => 0xBB,
        Key::BracketLeft => 0xDB,
        Key::BracketRight => 0xDD,
        Key::Backslash => 0xDC,
        Key::Semicolon => 0xBA,
        Key::Quote => 0xDE,
        Key::Backquote => 0xC0,
        Key::Comma => 0xBC,
        Key::Period => 0xBE,
        Key::Slash => 0xBF,
        Key::ContextMenu => 0x5D,
    })
}

fn unicode_input(unit: u16, key_up: bool) -> INPUT {
    let mut flags = KEYEVENTF_UNICODE;
    if key_up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: unit,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn mouse_move_input(position: MousePosition) -> Result<INPUT> {
    match position {
        MousePosition::Relative { dx, dy } => Ok(mouse_input(dx, dy, 0, MOUSEEVENTF_MOVE)),
        MousePosition::Absolute { x, y } => {
            let desktop = VirtualDesktop::current()?;
            let (dx, dy) = desktop.normalize(x, y);
            Ok(mouse_input(
                dx,
                dy,
                0,
                MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            ))
        }
    }
}

fn mouse_input(
    dx: i32,
    dy: i32,
    mouse_data: u32,
    flags: windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS,
) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: mouse_data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn mouse_button_flags(
    button: MouseButton,
    up: bool,
) -> (
    windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS,
    u32,
) {
    match (button, up) {
        (MouseButton::Left, false) => (MOUSEEVENTF_LEFTDOWN, 0),
        (MouseButton::Left, true) => (MOUSEEVENTF_LEFTUP, 0),
        (MouseButton::Right, false) => (MOUSEEVENTF_RIGHTDOWN, 0),
        (MouseButton::Right, true) => (MOUSEEVENTF_RIGHTUP, 0),
        (MouseButton::Middle, false) => (MOUSEEVENTF_MIDDLEDOWN, 0),
        (MouseButton::Middle, true) => (MOUSEEVENTF_MIDDLEUP, 0),
        (MouseButton::X1, false) => (MOUSEEVENTF_XDOWN, XBUTTON1),
        (MouseButton::X1, true) => (MOUSEEVENTF_XUP, XBUTTON1),
        (MouseButton::X2, false) => (MOUSEEVENTF_XDOWN, XBUTTON2),
        (MouseButton::X2, true) => (MOUSEEVENTF_XUP, XBUTTON2),
    }
}

#[derive(Debug, Clone, Copy)]
struct VirtualDesktop {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
}

impl VirtualDesktop {
    fn current() -> Result<Self> {
        let left = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let top = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        let height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
        if width <= 0 || height <= 0 {
            return Err(InputControlError::InvalidEvent(
                "virtual desktop size is unavailable".to_string(),
            ));
        }
        Ok(Self {
            left,
            top,
            width,
            height,
        })
    }

    fn normalize(&self, x: i32, y: i32) -> (i32, i32) {
        let right_span = (self.width - 1).max(1) as i64;
        let bottom_span = (self.height - 1).max(1) as i64;
        let dx = ((x - self.left) as i64 * 65_535 / right_span).clamp(0, 65_535) as i32;
        let dy = ((y - self.top) as i64 * 65_535 / bottom_span).clamp(0, 65_535) as i32;
        (dx, dy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_absolute_desktop_coordinates() {
        let desktop = VirtualDesktop {
            left: -100,
            top: 20,
            width: 200,
            height: 100,
        };
        assert_eq!(desktop.normalize(-100, 20), (0, 0));
        assert_eq!(desktop.normalize(99, 119), (65_535, 65_535));
    }
}
