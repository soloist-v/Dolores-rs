use crate::context::MAX_REVEALED_IMAGES_PER_TURN;
use crate::model::{ModelCapabilities, ModelModality};
use crate::tools::core::error::ToolError;
use crate::tools::{Invocation, ToolOutput, ToolSchema};
use anyhow::anyhow;
use async_trait::async_trait;
use serde_json::{Value, json};

pub(super) fn reveal_image_tool() -> crate::tools::Tool {
    RevealImage.into_tool()
}

struct RevealImage;

impl RevealImage {
    pub(crate) fn into_tool(self) -> crate::tools::Tool {
        let name = ({ "reveal_image" }).to_string();
        let schema = {
            let max_images = MAX_REVEALED_IMAGES_PER_TURN;
            ToolSchema {
                name: name.as_str().to_string(),
                description: format!(
                    "Reveal up to {max_images} previously hidden history images by image_id. Use this when a prior image is needed again. After this tool succeeds, inspect the revealed image directly in the following model context; do not call view_image for accepted image_ids or their internal source strings."
                ),
                parameters: json!({
                "image_ids": format!("array of string -- one to {max_images} Dolores image_id values from image metadata or hidden image placeholders")
                }),
                strict: None,
            }
        };
        let mut metadata = crate::tools::ToolMetadata::new(schema, "multimodal");
        metadata.required_capabilities =
            ModelCapabilities::with_input_modality(ModelModality::Image);
        crate::tools::Tool::client(metadata, self)
    }
}

#[async_trait]
impl crate::tools::ToolExecutor for RevealImage {
    async fn execute(&self, args: Value, context: &Invocation) -> Result<ToolOutput, ToolError> {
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
        let result = context.scope.context()?.lock().reveal_images(image_ids)?;
        let accepted_count = result.accepted.len();
        let ignored_count = result.ignored.len();
        Ok(ToolOutput::Json(json!({
            "accepted": result.accepted,
            "accepted_count": accepted_count,
            "ignored": result.ignored,
            "ignored_count": ignored_count,
            "max_per_call": MAX_REVEALED_IMAGES_PER_TURN,
            "message": "Accepted images are now visible in the model context. Inspect them directly; do not call view_image for these image_ids or their internal source strings. Extra or unknown ids were ignored."
        })))
    }
}
