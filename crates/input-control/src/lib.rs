//! Cross-platform keyboard and mouse control primitives for Dolores.
//!
//! The public API is intentionally platform-neutral. Platform backends implement
//! [`InputController`], while callers describe actions using [`InputEvent`].

#[cfg(windows)]
mod windows_sendinput;

#[derive(Debug, thiserror::Error)]
pub enum InputControlError {
    #[error("input control is not supported on this platform")]
    UnsupportedPlatform,
    #[error("invalid input event: {0}")]
    InvalidEvent(String),
    #[error("operating system accepted {sent} of {requested} input events")]
    PartialSend { requested: usize, sent: usize },
    #[error("operating system rejected the input event")]
    OsRejected,
}

pub type Result<T> = std::result::Result<T, InputControlError>;

const DEFAULT_PRESS_DELAY: std::time::Duration = std::time::Duration::from_millis(50);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    Escape,
    Tab,
    CapsLock,
    Shift,
    LeftShift,
    RightShift,
    Control,
    LeftControl,
    RightControl,
    Alt,
    LeftAlt,
    RightAlt,
    Meta,
    LeftMeta,
    RightMeta,
    Space,
    Enter,
    Backspace,
    Insert,
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    PrintScreen,
    ScrollLock,
    Pause,
    NumLock,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    F13,
    F14,
    F15,
    F16,
    F17,
    F18,
    F19,
    F20,
    F21,
    F22,
    F23,
    F24,
    Numpad0,
    Numpad1,
    Numpad2,
    Numpad3,
    Numpad4,
    Numpad5,
    Numpad6,
    Numpad7,
    Numpad8,
    Numpad9,
    NumpadAdd,
    NumpadSubtract,
    NumpadMultiply,
    NumpadDivide,
    NumpadDecimal,
    NumpadEnter,
    Minus,
    Equal,
    BracketLeft,
    BracketRight,
    Backslash,
    Semicolon,
    Quote,
    Backquote,
    Comma,
    Period,
    Slash,
    ContextMenu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MousePosition {
    /// Relative movement in pixels.
    Relative { dx: i32, dy: i32 },
    /// Absolute desktop coordinates in physical pixels.
    Absolute { x: i32, y: i32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollAxis {
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputEvent {
    KeyDown(Key),
    KeyUp(Key),
    Text(String),
    MouseMove(MousePosition),
    MouseButtonDown(MouseButton),
    MouseButtonUp(MouseButton),
    MouseWheel { axis: ScrollAxis, delta: i32 },
    Sleep(std::time::Duration),
}

pub trait InputController: Send + Sync {
    fn send_events(&self, events: &[InputEvent]) -> Result<()>;

    fn key_down(&self, key: Key) -> Result<()> {
        self.send_events(&[InputEvent::KeyDown(key)])
    }

    fn key_up(&self, key: Key) -> Result<()> {
        self.send_events(&[InputEvent::KeyUp(key)])
    }

    fn press_key(&self, key: Key) -> Result<()> {
        self.send_events(&[
            InputEvent::KeyDown(key),
            InputEvent::Sleep(DEFAULT_PRESS_DELAY),
            InputEvent::KeyUp(key),
        ])
    }

    /// Press a keyboard chord such as `Ctrl+C`.
    ///
    /// Keys are pressed in the provided order and released in reverse order.
    fn key_combo(&self, keys: &[Key]) -> Result<()> {
        if keys.is_empty() {
            return Err(InputControlError::InvalidEvent(
                "key combo must contain at least one key".to_string(),
            ));
        }
        let mut events = Vec::with_capacity(keys.len() * 2);
        events.extend(keys.iter().copied().map(InputEvent::KeyDown));
        events.push(InputEvent::Sleep(DEFAULT_PRESS_DELAY));
        events.extend(keys.iter().rev().copied().map(InputEvent::KeyUp));
        self.send_events(&events)
    }

    fn type_text(&self, text: impl Into<String>) -> Result<()> {
        self.send_events(&[InputEvent::Text(text.into())])
    }

    fn move_mouse(&self, position: MousePosition) -> Result<()> {
        self.send_events(&[InputEvent::MouseMove(position)])
    }

    fn mouse_down(&self, button: MouseButton) -> Result<()> {
        self.send_events(&[InputEvent::MouseButtonDown(button)])
    }

    fn mouse_up(&self, button: MouseButton) -> Result<()> {
        self.send_events(&[InputEvent::MouseButtonUp(button)])
    }

    fn click(&self, button: MouseButton) -> Result<()> {
        self.send_events(&[
            InputEvent::MouseButtonDown(button),
            InputEvent::Sleep(DEFAULT_PRESS_DELAY),
            InputEvent::MouseButtonUp(button),
        ])
    }

    fn double_click(&self, button: MouseButton) -> Result<()> {
        self.send_events(&[
            InputEvent::MouseButtonDown(button),
            InputEvent::Sleep(DEFAULT_PRESS_DELAY),
            InputEvent::MouseButtonUp(button),
            InputEvent::Sleep(DEFAULT_PRESS_DELAY),
            InputEvent::MouseButtonDown(button),
            InputEvent::Sleep(DEFAULT_PRESS_DELAY),
            InputEvent::MouseButtonUp(button),
        ])
    }

    /// Run arbitrary keyboard or mouse events while keyboard modifiers are held.
    ///
    /// This covers combinations such as `Shift+Click`, `Ctrl+Wheel`, or
    /// `Alt+Drag` without merging mouse buttons into the keyboard [`Key`] enum.
    fn with_modifiers(&self, modifiers: &[Key], events: &[InputEvent]) -> Result<()> {
        if modifiers.is_empty() {
            return self.send_events(events);
        }
        let mut combined = Vec::with_capacity(modifiers.len() * 2 + events.len());
        combined.extend(modifiers.iter().copied().map(InputEvent::KeyDown));
        combined.extend_from_slice(events);
        combined.extend(modifiers.iter().rev().copied().map(InputEvent::KeyUp));
        self.send_events(&combined)
    }

    fn modified_click(&self, modifiers: &[Key], button: MouseButton) -> Result<()> {
        if modifiers.is_empty() {
            return self.click(button);
        }
        let mut events = Vec::with_capacity(modifiers.len() * 2 + 3);
        events.extend(modifiers.iter().copied().map(InputEvent::KeyDown));
        events.push(InputEvent::MouseButtonDown(button));
        events.push(InputEvent::Sleep(DEFAULT_PRESS_DELAY));
        events.push(InputEvent::MouseButtonUp(button));
        events.extend(modifiers.iter().rev().copied().map(InputEvent::KeyUp));
        self.send_events(&events)
    }

    fn scroll(&self, axis: ScrollAxis, delta: i32) -> Result<()> {
        self.send_events(&[InputEvent::MouseWheel { axis, delta }])
    }
}

#[cfg(windows)]
pub use windows_sendinput::SendInputController;

#[cfg(not(windows))]
#[derive(Debug, Default, Clone, Copy)]
pub struct SendInputController;

#[cfg(not(windows))]
impl SendInputController {
    pub fn new() -> Self {
        Self
    }
}

#[cfg(not(windows))]
impl InputController for SendInputController {
    fn send_events(&self, _events: &[InputEvent]) -> Result<()> {
        Err(InputControlError::UnsupportedPlatform)
    }
}

pub fn default_controller() -> SendInputController {
    SendInputController::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct RecordingController {
        events: Mutex<Vec<InputEvent>>,
    }

    impl InputController for RecordingController {
        fn send_events(&self, events: &[InputEvent]) -> Result<()> {
            self.events.lock().unwrap().extend_from_slice(events);
            Ok(())
        }
    }

    #[test]
    fn key_combo_releases_keys_in_reverse_order() {
        let controller = RecordingController::default();
        controller.key_combo(&[Key::Control, Key::C]).unwrap();
        let events = controller.events.lock().unwrap().clone();
        assert_eq!(
            events,
            vec![
                InputEvent::KeyDown(Key::Control),
                InputEvent::KeyDown(Key::C),
                InputEvent::Sleep(DEFAULT_PRESS_DELAY),
                InputEvent::KeyUp(Key::C),
                InputEvent::KeyUp(Key::Control),
            ]
        );
    }

    #[test]
    fn modified_click_keeps_mouse_button_separate_from_keys() {
        let controller = RecordingController::default();
        controller
            .modified_click(&[Key::Shift], MouseButton::Left)
            .unwrap();
        let events = controller.events.lock().unwrap().clone();
        assert_eq!(
            events,
            vec![
                InputEvent::KeyDown(Key::Shift),
                InputEvent::MouseButtonDown(MouseButton::Left),
                InputEvent::Sleep(DEFAULT_PRESS_DELAY),
                InputEvent::MouseButtonUp(MouseButton::Left),
                InputEvent::KeyUp(Key::Shift),
            ]
        );
    }

    #[test]
    fn double_click_sends_two_clicks() {
        let controller = RecordingController::default();
        controller.double_click(MouseButton::Left).unwrap();
        let events = controller.events.lock().unwrap().clone();
        assert_eq!(
            events,
            vec![
                InputEvent::MouseButtonDown(MouseButton::Left),
                InputEvent::Sleep(DEFAULT_PRESS_DELAY),
                InputEvent::MouseButtonUp(MouseButton::Left),
                InputEvent::Sleep(DEFAULT_PRESS_DELAY),
                InputEvent::MouseButtonDown(MouseButton::Left),
                InputEvent::Sleep(DEFAULT_PRESS_DELAY),
                InputEvent::MouseButtonUp(MouseButton::Left),
            ]
        );
    }

    #[test]
    fn press_key_includes_press_delay() {
        let controller = RecordingController::default();
        controller.press_key(Key::Enter).unwrap();
        let events = controller.events.lock().unwrap().clone();
        assert_eq!(
            events,
            vec![
                InputEvent::KeyDown(Key::Enter),
                InputEvent::Sleep(DEFAULT_PRESS_DELAY),
                InputEvent::KeyUp(Key::Enter),
            ]
        );
    }
}
