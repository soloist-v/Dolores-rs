use crate::context::{AgentContext, MAX_REVEALED_IMAGES_PER_TURN};
use crate::model::{ModelCapabilities, ModelModality};
use crate::tools::core::error::ToolError;
use crate::tools::{ToolHandler, ToolHandlerOutput, ToolInvocationContext, ToolSchema};
use anyhow::anyhow;
use async_trait::async_trait;
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::{Arc, LazyLock};

pub(super) fn reveal_image_tool(context: Arc<Mutex<AgentContext>>) -> Box<dyn ToolHandler> {
    Box::new(RevealImage { context })
}

struct RevealImage {
    context: Arc<Mutex<AgentContext>>,
}

#[async_trait]
impl ToolHandler for RevealImage {
    fn name(&self) -> &str {
        "reveal_image"
    }
    fn toolset(&self) -> &'static str {
        "multimodal"
    }
    fn schema(&self) -> ToolSchema {
        let max_images = MAX_REVEALED_IMAGES_PER_TURN;
        ToolSchema {
            name: self.name().to_string(),
            description: format!(
                "Reveal up to {max_images} previously hidden history images by image_id. Use this when a prior image is needed again. After this tool succeeds, inspect the revealed image directly in the following model context; do not call view_image for accepted image_ids or their internal source strings."
            ),
            parameters: json!({
            "image_ids": format!("array of string -- one to {max_images} Dolores image_id values from image metadata or hidden image placeholders")
            }),
            strict: None,
        }
    }
    async fn execute(
        &self,
        args: Value,
        _context: &ToolInvocationContext,
    ) -> Result<ToolHandlerOutput, ToolError> {
        let image_ids = args
            .get("image_ids")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("image_ids must be an array"))?
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .collect::<Vec<_>>();
        let result = self.context.lock().reveal_images(image_ids)?;
        let accepted_count = result.accepted.len();
        let ignored_count = result.ignored.len();
        Ok(ToolHandlerOutput::Json(json!({
            "accepted": result.accepted,
            "accepted_count": accepted_count,
            "ignored": result.ignored,
            "ignored_count": ignored_count,
            "max_per_call": MAX_REVEALED_IMAGES_PER_TURN,
            "message": "Accepted images are now visible in the model context. Inspect them directly; do not call view_image for these image_ids or their internal source strings. Extra or unknown ids were ignored."
        })))
    }
    fn examples(&self) -> Vec<String> {
        vec![r#"{"image_ids":["b8f4a2d9c3e24df48d414c5b1a03a111"]}"#.to_string()]
    }
    fn required_model_capabilities(&self) -> &ModelCapabilities {
        static REQUIRED: LazyLock<ModelCapabilities> =
            LazyLock::new(|| ModelCapabilities::with_input_modality(ModelModality::Image));
        &REQUIRED
    }
}
