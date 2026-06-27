use anyhow::{anyhow, bail};
use computer_control::Key;
use serde_json::Value;

pub(super) fn parse_keys(value: Option<&Value>) -> anyhow::Result<Vec<Key>> {
    let keys = value
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("keys array is required"))?;
    if keys.is_empty() {
        bail!("keys array must not be empty");
    }
    keys.iter()
        .map(|value| {
            value
                .as_str()
                .ok_or_else(|| anyhow!("key names must be strings"))
                .and_then(key_from_str)
        })
        .collect()
}

pub(super) fn key_from_str(value: &str) -> anyhow::Result<Key> {
    match super::utils::normalize_name(value).as_str() {
        "a" => Ok(Key::A),
        "b" => Ok(Key::B),
        "c" => Ok(Key::C),
        "d" => Ok(Key::D),
        "e" => Ok(Key::E),
        "f" => Ok(Key::F),
        "g" => Ok(Key::G),
        "h" => Ok(Key::H),
        "i" => Ok(Key::I),
        "j" => Ok(Key::J),
        "k" => Ok(Key::K),
        "l" => Ok(Key::L),
        "m" => Ok(Key::M),
        "n" => Ok(Key::N),
        "o" => Ok(Key::O),
        "p" => Ok(Key::P),
        "q" => Ok(Key::Q),
        "r" => Ok(Key::R),
        "s" => Ok(Key::S),
        "t" => Ok(Key::T),
        "u" => Ok(Key::U),
        "v" => Ok(Key::V),
        "w" => Ok(Key::W),
        "x" => Ok(Key::X),
        "y" => Ok(Key::Y),
        "z" => Ok(Key::Z),
        "0" | "digit0" => Ok(Key::Digit0),
        "1" | "digit1" => Ok(Key::Digit1),
        "2" | "digit2" => Ok(Key::Digit2),
        "3" | "digit3" => Ok(Key::Digit3),
        "4" | "digit4" => Ok(Key::Digit4),
        "5" | "digit5" => Ok(Key::Digit5),
        "6" | "digit6" => Ok(Key::Digit6),
        "7" | "digit7" => Ok(Key::Digit7),
        "8" | "digit8" => Ok(Key::Digit8),
        "9" | "digit9" => Ok(Key::Digit9),
        "escape" | "esc" => Ok(Key::Escape),
        "tab" => Ok(Key::Tab),
        "capslock" => Ok(Key::CapsLock),
        "shift" => Ok(Key::Shift),
        "leftshift" => Ok(Key::LeftShift),
        "rightshift" => Ok(Key::RightShift),
        "control" | "ctrl" => Ok(Key::Control),
        "leftcontrol" | "leftctrl" => Ok(Key::LeftControl),
        "rightcontrol" | "rightctrl" => Ok(Key::RightControl),
        "alt" => Ok(Key::Alt),
        "leftalt" => Ok(Key::LeftAlt),
        "rightalt" => Ok(Key::RightAlt),
        "meta" | "win" | "windows" | "command" | "cmd" => Ok(Key::Meta),
        "leftmeta" | "leftwin" | "leftwindows" => Ok(Key::LeftMeta),
        "rightmeta" | "rightwin" | "rightwindows" => Ok(Key::RightMeta),
        "space" => Ok(Key::Space),
        "enter" | "return" => Ok(Key::Enter),
        "backspace" => Ok(Key::Backspace),
        "insert" | "ins" => Ok(Key::Insert),
        "delete" | "del" => Ok(Key::Delete),
        "home" => Ok(Key::Home),
        "end" => Ok(Key::End),
        "pageup" => Ok(Key::PageUp),
        "pagedown" => Ok(Key::PageDown),
        "arrowup" | "up" => Ok(Key::ArrowUp),
        "arrowdown" | "down" => Ok(Key::ArrowDown),
        "arrowleft" | "left" => Ok(Key::ArrowLeft),
        "arrowright" | "right" => Ok(Key::ArrowRight),
        "printscreen" | "prtsc" => Ok(Key::PrintScreen),
        "scrolllock" => Ok(Key::ScrollLock),
        "pause" => Ok(Key::Pause),
        "numlock" => Ok(Key::NumLock),
        "f1" => Ok(Key::F1),
        "f2" => Ok(Key::F2),
        "f3" => Ok(Key::F3),
        "f4" => Ok(Key::F4),
        "f5" => Ok(Key::F5),
        "f6" => Ok(Key::F6),
        "f7" => Ok(Key::F7),
        "f8" => Ok(Key::F8),
        "f9" => Ok(Key::F9),
        "f10" => Ok(Key::F10),
        "f11" => Ok(Key::F11),
        "f12" => Ok(Key::F12),
        "minus" | "-" => Ok(Key::Minus),
        "equal" | "=" => Ok(Key::Equal),
        "bracketleft" | "[" => Ok(Key::BracketLeft),
        "bracketright" | "]" => Ok(Key::BracketRight),
        "backslash" | "\\" => Ok(Key::Backslash),
        "semicolon" | ";" => Ok(Key::Semicolon),
        "quote" | "'" => Ok(Key::Quote),
        "backquote" | "`" => Ok(Key::Backquote),
        "comma" | "," => Ok(Key::Comma),
        "period" | "." => Ok(Key::Period),
        "slash" | "/" => Ok(Key::Slash),
        "contextmenu" | "menu" => Ok(Key::ContextMenu),
        other => bail!("unknown key: {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_key_aliases() {
        assert_eq!(key_from_str("Ctrl").unwrap(), Key::Control);
        assert_eq!(key_from_str("ArrowLeft").unwrap(), Key::ArrowLeft);
        assert_eq!(key_from_str("[").unwrap(), Key::BracketLeft);
    }
}
