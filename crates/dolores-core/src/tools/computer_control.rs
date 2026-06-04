use crate::config::ConfigTemplateContext;
use crate::model::{ModelCapabilities, ModelModality};
use crate::tools::multimodal::{
    SyntheticImageAttachment, SyntheticImageSource, synthetic_image_tool_output,
};
use crate::tools::{ToolHandlerOutput, ToolInvocationContext, ToolSpec};
use anyhow::{Result, anyhow, bail};
use computer_control::{
    CaptureRect, ComputerControl, CursorPosition, Key, MouseButton, MousePosition,
    ScreenshotOptions, ScrollAxis,
};
use serde_json::{Value, json};
use uuid::Uuid;

pub fn create_computer_control_tool(
    _config: ConfigTemplateContext,
    _tool_config: Option<Value>,
) -> Result<ToolSpec> {
    let (screen_width, screen_height) = computer_control::screen_size();
    let mut tool = ToolSpec::new_with_context(
        "computer_use",
        format!(
            "Observe and use the local computer through desktop screenshots, mouse, and keyboard actions. Use action=\"screenshot\" to capture the desktop; accepted screenshots become visible immediately as synthetic user observations and include a visible marker at the current mouse position. Every action result includes the current mouse_position. Current screen size is {screen_width}x{screen_height}. For a full desktop screenshot, omit rect. Use action=\"move_mouse\"/\"click\"/\"scroll\" for mouse control, action=\"type_text\" or action=\"key_combo\" for keyboard input. Prefer screenshot before taking destructive UI actions."
        ),
        json!({
            "action": {
                "type": "string",
                "enum": ["screenshot", "move_mouse", "click", "double_click", "type_text", "key_combo", "scroll"],
                "description": "Computer control action."
            },
            "rect": {
                "type": "array",
                "description": "Optional screenshot rectangle [left, top, width, height]. Omit rect for the full desktop.",
                "items": {"type": "integer", "minimum": 0},
                "minItems": 4,
                "maxItems": 4
            },
            "show_cursor": {"type": "boolean", "description": "For action=screenshot. Whether to draw a visible marker at the current mouse position. Defaults to true."},
            "label": {"type": "string", "description": "Optional short name for a screenshot so it can be referenced later."},
            "description": {"type": "string", "description": "Optional note describing what the screenshot should be used to inspect."},
            "x": {"type": "integer", "description": "Absolute screen x coordinate for mouse actions."},
            "y": {"type": "integer", "description": "Absolute screen y coordinate for mouse actions."},
            "dx": {"type": "integer", "description": "Relative mouse x movement."},
            "dy": {"type": "integer", "description": "Relative mouse y movement."},
            "button": {"type": "string", "enum": ["left", "right", "middle", "x1", "x2"], "description": "Mouse button for click/double_click, default left."},
            "text": {"type": "string", "description": "Text to type for action=type_text."},
            "keys": {"type": "array", "items": {"type": "string"}, "description": "Key names for action=key_combo, e.g. ['Control','C']."},
            "axis": {"type": "string", "enum": ["vertical", "horizontal"], "description": "Scroll axis, default vertical."},
            "delta": {"type": "integer", "description": "Scroll delta in wheel notches, positive or negative."}
        }),
        move |context: ToolInvocationContext, args: Value| async move {
            run_computer_control_action(context, args).await
        },
    );
    tool.examples.push(r#"{"action":"screenshot"}"#.to_string());
    tool.examples.push(
        r#"{"action":"screenshot","label":"desktop_after_click","description":"Inspect the current desktop state"}"#.to_string(),
    );
    tool.examples
        .push(r#"{"action":"click","x":100,"y":200,"button":"left"}"#.to_string());
    tool.examples
        .push(r#"{"action":"key_combo","keys":["Control","L"]}"#.to_string());
    tool.required_model_capabilities = ModelCapabilities::with_input_modality(ModelModality::Image);
    Ok(tool)
}

async fn run_computer_control_action(
    context: ToolInvocationContext,
    args: Value,
) -> Result<ToolHandlerOutput> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow!("action is required"))?;
    match action {
        "screenshot" => screenshot_action(context, args).await,
        "move_mouse" => input_action(args, |controller, args| {
            controller.move_mouse(mouse_position(args)?)
        })
        .map(ToolHandlerOutput::Json),
        "click" => input_action(args, |controller, args| {
            if args.get("x").is_some()
                || args.get("y").is_some()
                || args.get("dx").is_some()
                || args.get("dy").is_some()
            {
                controller.move_mouse(mouse_position(args)?)?;
            }
            controller.click(mouse_button(args.get("button").and_then(Value::as_str))?)
        })
        .map(ToolHandlerOutput::Json),
        "double_click" => input_action(args, |controller, args| {
            if args.get("x").is_some()
                || args.get("y").is_some()
                || args.get("dx").is_some()
                || args.get("dy").is_some()
            {
                controller.move_mouse(mouse_position(args)?)?;
            }
            controller.double_click(mouse_button(args.get("button").and_then(Value::as_str))?)
        })
        .map(ToolHandlerOutput::Json),
        "type_text" => input_action(args, |controller, args| {
            let text = args.get("text").and_then(Value::as_str).unwrap_or("");
            controller.type_text(text)
        })
        .map(ToolHandlerOutput::Json),
        "key_combo" => input_action(args, |controller, args| {
            let keys = parse_keys(args.get("keys"))?;
            controller.key_combo(&keys)
        })
        .map(ToolHandlerOutput::Json),
        "scroll" => input_action(args, |controller, args| {
            if args.get("x").is_some()
                || args.get("y").is_some()
                || args.get("dx").is_some()
                || args.get("dy").is_some()
            {
                controller.move_mouse(mouse_position(args)?)?;
            }
            let axis = scroll_axis(args.get("axis").and_then(Value::as_str))?;
            let delta = args.get("delta").and_then(Value::as_i64).unwrap_or(-1) as i32;
            controller.scroll(axis, delta)
        })
        .map(ToolHandlerOutput::Json),
        other => bail!("unknown computer_use action: {other}"),
    }
}

async fn screenshot_action(
    context: ToolInvocationContext,
    args: Value,
) -> Result<ToolHandlerOutput> {
    let rect = parse_rect(args.get("rect"))?;
    let options = ScreenshotOptions {
        show_cursor_marker: args
            .get("show_cursor")
            .and_then(Value::as_bool)
            .unwrap_or(true),
    };
    let result = tokio::task::spawn_blocking(move || {
        ComputerControl::new().screenshot_jpeg_with_options(rect, options)
    })
    .await??;
    let image_id = Uuid::new_v4().simple().to_string();
    let label = args
        .get("label")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("computer_screenshot");
    let description = args
        .get("description")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("screenshot captured by computer_use");
    let byte_len = result.bytes.len();
    synthetic_image_tool_output(
        &context,
        SyntheticImageAttachment {
            image_id: image_id.clone(),
            source: SyntheticImageSource::Bytes {
                source: format!("computer_use:screenshot:{image_id}"),
                bytes: result.bytes,
            },
            mime: "image/jpeg".to_string(),
            label: label.to_string(),
            description: description.to_string(),
            extra: json!({
                    "screenshot": {
                "width": result.width,
                "height": result.height,
                "bytes": byte_len,
                "format": result.format,
                "screen_size": {
                    "width": computer_control::screen_size().0,
                    "height": computer_control::screen_size().1,
                },
                "mouse_position": result.mouse_position.map(cursor_position_json)
            }}),
        },
    )
    .await
}

fn input_action(
    args: Value,
    f: impl FnOnce(&ComputerControl, &Value) -> Result<()> + Send + 'static,
) -> Result<Value> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("input")
        .to_string();
    f(&ComputerControl::new(), &args)?;
    Ok(json!({
        "action": action,
        "status": "ok",
        "mouse_position": current_mouse_position_json()
    }))
}

fn current_mouse_position_json() -> Value {
    match computer_control::cursor_position() {
        Ok(position) => cursor_position_json(position),
        Err(error) => json!({
            "available": false,
            "error": error.to_string()
        }),
    }
}

fn cursor_position_json(position: CursorPosition) -> Value {
    json!({
        "available": true,
        "x": position.x,
        "y": position.y,
    })
}

fn mouse_position(args: &Value) -> Result<MousePosition> {
    if let (Some(x), Some(y)) = (
        args.get("x").and_then(Value::as_i64),
        args.get("y").and_then(Value::as_i64),
    ) {
        return Ok(MousePosition::Absolute {
            x: x as i32,
            y: y as i32,
        });
    }
    if let Some(x) = args.get("x").and_then(Value::as_i64) {
        bail!("y is required when x is provided for absolute mouse movement: {x}");
    }
    if let Some(y) = args.get("y").and_then(Value::as_i64) {
        bail!("x is required when y is provided for absolute mouse movement: {y}");
    }
    Ok(MousePosition::Relative {
        dx: args.get("dx").and_then(Value::as_i64).unwrap_or(0) as i32,
        dy: args.get("dy").and_then(Value::as_i64).unwrap_or(0) as i32,
    })
}

fn parse_rect(value: Option<&Value>) -> Result<Option<CaptureRect>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let items = value
        .as_array()
        .ok_or_else(|| anyhow!("rect must be [left, top, width, height]"))?;
    if items.len() != 4 {
        bail!("rect must contain exactly 4 values: [left, top, width, height]");
    }
    let number = |index: usize| -> Result<u32> {
        let value = items[index]
            .as_u64()
            .ok_or_else(|| anyhow!("rect must contain non-negative integers"))?;
        u32::try_from(value).map_err(|_| anyhow!("rect values must fit in u32"))
    };
    Ok(Some(CaptureRect {
        left: number(0)?,
        top: number(1)?,
        width: number(2)?,
        height: number(3)?,
    }))
}

fn mouse_button(value: Option<&str>) -> Result<MouseButton> {
    match normalize_name(value.unwrap_or("left")).as_str() {
        "left" => Ok(MouseButton::Left),
        "right" => Ok(MouseButton::Right),
        "middle" => Ok(MouseButton::Middle),
        "x1" => Ok(MouseButton::X1),
        "x2" => Ok(MouseButton::X2),
        other => bail!("unknown mouse button: {other}"),
    }
}

fn scroll_axis(value: Option<&str>) -> Result<ScrollAxis> {
    match normalize_name(value.unwrap_or("vertical")).as_str() {
        "vertical" | "v" => Ok(ScrollAxis::Vertical),
        "horizontal" | "h" => Ok(ScrollAxis::Horizontal),
        other => bail!("unknown scroll axis: {other}"),
    }
}

fn parse_keys(value: Option<&Value>) -> Result<Vec<Key>> {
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

fn key_from_str(value: &str) -> Result<Key> {
    match normalize_name(value).as_str() {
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

fn normalize_name(value: &str) -> String {
    value
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|ch| {
            ch.is_ascii_alphanumeric()
                || matches!(
                    ch,
                    '-' | '=' | '[' | ']' | '\\' | ';' | '\'' | '`' | ',' | '.' | '/'
                )
        })
        .collect()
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

    #[test]
    fn parses_rect() {
        let rect = parse_rect(Some(&json!([1, 2, 3, 4]))).unwrap().unwrap();
        assert_eq!(rect.left, 1);
        assert_eq!(rect.top, 2);
        assert_eq!(rect.width, 3);
        assert_eq!(rect.height, 4);
    }

    #[test]
    fn rect_requires_exactly_four_non_negative_integers() {
        assert!(parse_rect(Some(&json!([1, 2, 3]))).is_err());
        assert!(parse_rect(Some(&json!([1, 2, 3, -1]))).is_err());
        assert!(parse_rect(Some(&json!({"left": 1}))).is_err());
    }

    #[test]
    fn schema_exposes_double_click_action() {
        let temp = tempfile::tempdir().unwrap();
        let tool = create_computer_control_tool(
            ConfigTemplateContext {
                data_home: temp.path().join("data"),
                workspace: temp.path().to_path_buf(),
                config_dir: temp.path().join(".dolores"),
                exe_dir: temp.path().join("bin"),
                session_id: "sid".to_string(),
                session_dir: temp.path().join("session"),
                private_dir: temp.path().join("private"),
                process_dir: temp.path().join("processes"),
            },
            None,
        )
        .unwrap();
        assert!(
            tool.input_schema["action"]["enum"]
                .as_array()
                .unwrap()
                .contains(&json!("double_click"))
        );
        assert_eq!(tool.input_schema["rect"]["type"], "array");
        assert_eq!(tool.input_schema["rect"]["minItems"], 4);
        assert_eq!(tool.input_schema["rect"]["maxItems"], 4);
    }
}
