use crate::context::{AgentContext, MAX_REVEALED_IMAGES_PER_TURN};
use crate::model::{ModelCapabilities, ModelModality};
use crate::tools::ToolSpec;
use anyhow::anyhow;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::Mutex;

pub(super) fn reveal_image_tool(context: Arc<Mutex<AgentContext>>) -> ToolSpec {
    let max_images = MAX_REVEALED_IMAGES_PER_TURN;
    let mut tool = ToolSpec::new(
        "reveal_image",
        format!(
            "Reveal up to {max_images} previously hidden history images by image_id. Use this when a prior image is needed again. After this tool succeeds, inspect the revealed image directly in the following model context; do not call view_image for accepted image_ids or their internal source strings."
        ),
        json!({
            "image_ids": format!("array of string -- one to {max_images} Dolores image_id values from image metadata or hidden image placeholders")
        }),
        move |args: Value| {
            let context = context.clone();
            async move {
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
                let result = context.lock().await.reveal_images(image_ids)?;
                let accepted_count = result.accepted.len();
                let ignored_count = result.ignored.len();
                Ok(json!({
                    "accepted": result.accepted,
                    "accepted_count": accepted_count,
                    "ignored": result.ignored,
                    "ignored_count": ignored_count,
                    "max_per_call": MAX_REVEALED_IMAGES_PER_TURN,
                    "message": "Accepted images are now visible in the model context. Inspect them directly; do not call view_image for these image_ids or their internal source strings. Extra or unknown ids were ignored."
                }))
            }
        },
    );
    tool.examples
        .push(r#"{"image_ids":["b8f4a2d9c3e24df48d414c5b1a03a111"]}"#.to_string());
    tool.required_model_capabilities = ModelCapabilities::with_input_modality(ModelModality::Image);
    tool
}
