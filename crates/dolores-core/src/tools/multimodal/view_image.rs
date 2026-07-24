use super::attachment::{
    SyntheticImageAttachment, SyntheticImageSource, infer_image_mime, synthetic_image_tool_output,
};
use crate::input::is_image_mime;
use crate::model::{ModelCapabilities, ModelModality};
use crate::tools::core::error::ToolError;
use crate::tools::{SideEffect, ToolHandler, ToolHandlerOutput, ToolInvocationContext, ToolSchema};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::sync::LazyLock;
use uuid::Uuid;

pub(super) fn make() -> Box<dyn ToolHandler> {
    Box::new(ViewImage)
}

struct ViewImage;

#[async_trait]
impl ToolHandler for ViewImage {
    fn name(&self) -> &str {
        "view_image"
    }
    fn toolset(&self) -> &'static str {
        "multimodal"
    }
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: self.name().to_string(),
            description: "Attach an external image for visual inspection. Provide only a real local path, file:// URL, or http(s) URL. Do not use this tool for Dolores image_id values or internal sources such as computer_use:screenshot:*; use reveal_image for prior hidden images instead.".to_string(),
            parameters: json!({
            "source": "string -- workspace-relative path, absolute local path, file:// URL, or http(s) image URL",
            "mime": "string optional -- image MIME type such as image/png or image/jpeg; inferred from source when omitted",
            "label": "string optional but recommended -- stable short name for the image, e.g. 'login_error_screenshot'",
            "description": "string optional -- why this image is being viewed or what should be inspected"
            }),
            strict: None,
        }
    }
    async fn execute(
        &self,
        args: Value,
        context: &ToolInvocationContext,
    ) -> Result<ToolHandlerOutput, ToolError> {
        let source = args
            .get("source")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| anyhow::anyhow!("source is required"))?;
        let mime = args
            .get("mime")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| infer_image_mime(source).to_string());
        if !is_image_mime(&mime) {
            return Err(ToolError::other(format!(
                "view_image requires an image MIME type, got {mime}"
            )));
        }
        let label = args
            .get("label")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("image");
        let description = args
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("image requested by the model");
        let image_id = Uuid::new_v4().simple().to_string();
        Ok(synthetic_image_tool_output(
            context,
            SyntheticImageAttachment {
                image_id,
                source: SyntheticImageSource::Reference(source.to_string()),
                mime,
                label: label.to_string(),
                description: description.to_string(),
                extra: Value::Null,
            },
        )
        .await?)
    }
    fn parallel_safe(&self) -> bool {
        true
    }
    fn side_effect(&self) -> SideEffect {
        SideEffect::Read
    }
    fn emoji(&self) -> &'static str {
        "🖼"
    }
    fn examples(&self) -> Vec<String> {
        vec![
            r#"{"source":"screenshots/page.png","label":"page_screenshot","description":"Inspect this screenshot"}"#.to_string(),
        ]
    }
    fn required_model_capabilities(&self) -> &ModelCapabilities {
        static REQUIRED: LazyLock<ModelCapabilities> =
            LazyLock::new(|| ModelCapabilities::with_input_modality(ModelModality::Image));
        &REQUIRED
    }
}
