use super::mouse::{mouse_button, scroll_axis};
use crate::tools::computer_control::key::parse_keys;
use crate::tools::multimodal::attachment::{
    SyntheticImageAttachment, SyntheticImageSource, synthetic_image_tool_output,
};
use crate::tools::{ToolHandlerOutput, ToolInvocationContext};
use anyhow::{Result, anyhow, bail};
use computer_control::{
    CaptureRect, ComputerControl, CursorPosition, MousePosition, ScreenshotOptions,
};
use serde_json::{Value, json};
use uuid::Uuid;

pub(super) async fn computer_control(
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

#[cfg(test)]
mod tests {
    use super::*;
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
}
