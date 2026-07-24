mod key;
mod mouse;
mod tool_impl;
mod utils;

use crate::model::{ModelCapabilities, ModelModality};
use crate::tools::core::error::ToolError;
use crate::tools::{ToolHandler, ToolHandlerOutput, ToolInvocationContext, ToolSchema};
use anyhow::Result;
use async_trait::async_trait;
use serde_json::{Value, json};
use std::sync::LazyLock;
pub const NAME: &str = "computer_use";
pub fn create_computer_control_tool() -> Result<Box<dyn ToolHandler>> {
    Ok(Box::new(ComputerUse))
}

struct ComputerUse;

#[async_trait]
impl ToolHandler for ComputerUse {
    fn name(&self) -> &str {
        NAME
    }
    fn toolset(&self) -> &'static str {
        "computer"
    }
    fn schema(&self) -> ToolSchema {
        let (screen_width, screen_height) = computer_control::screen_size();
        ToolSchema {
            name: NAME.to_string(),
            description: format!(
                "Observe and use the local computer through desktop screenshots, mouse, and keyboard actions. Use action=\"screenshot\" to capture the desktop; accepted screenshots become visible immediately as synthetic user observations and include a visible marker at the current mouse position. Every action result includes the current mouse_position. Current screen size is {screen_width}x{screen_height}. For a full desktop screenshot, omit rect. Use action=\"move_mouse\"/\"click\"/\"scroll\" for mouse control, action=\"type_text\" or action=\"key_combo\" for keyboard input. Prefer screenshot before taking destructive UI actions."
            ),
            parameters: json!({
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
            strict: None,
        }
    }
    async fn execute(
        &self,
        args: Value,
        ctx: &ToolInvocationContext,
    ) -> Result<ToolHandlerOutput, ToolError> {
        Ok(tool_impl::computer_control(ctx.clone(), args).await?)
    }
    fn emoji(&self) -> &'static str {
        "🖥"
    }
    fn examples(&self) -> Vec<String> {
        vec![
            r#"{"action":"screenshot"}"#.to_string(),
            r#"{"action":"screenshot","label":"desktop_after_click","description":"Inspect the current desktop state"}"#.to_string(),
            r#"{"action":"click","x":100,"y":200,"button":"left"}"#.to_string(),
            r#"{"action":"key_combo","keys":["Control","L"]}"#.to_string(),
        ]
    }
    fn required_model_capabilities(&self) -> &ModelCapabilities {
        static REQUIRED: LazyLock<ModelCapabilities> =
            LazyLock::new(|| ModelCapabilities::with_input_modality(ModelModality::Image));
        &REQUIRED
    }
}
