use super::attachment::{
    SyntheticImageAttachment, SyntheticImageSource, infer_image_mime, synthetic_image_tool_output,
};
use crate::input::is_image_mime;
use crate::model::{ModelCapabilities, ModelModality};
use crate::tools::{ToolInvocationContext, ToolSpec};
use anyhow::bail;
use serde_json::{Value, json};
use uuid::Uuid;

pub(super) fn make() -> ToolSpec {
    let mut tool = ToolSpec::new_with_context(
        "view_image",
        "Attach an external image for visual inspection. Provide only a real local path, file:// URL, or http(s) URL. Do not use this tool for Dolores image_id values or internal sources such as computer_use:screenshot:*; use reveal_image for prior hidden images instead.",
        json!({
            "source": "string -- workspace-relative path, absolute local path, file:// URL, or http(s) image URL",
            "mime": "string optional -- image MIME type such as image/png or image/jpeg; inferred from source when omitted",
            "label": "string optional but recommended -- stable short name for the image, e.g. 'login_error_screenshot'",
            "description": "string optional -- why this image is being viewed or what should be inspected"
        }),
        move |context: ToolInvocationContext, args: Value| async move {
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
                bail!("view_image requires an image MIME type, got {mime}");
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
            synthetic_image_tool_output(
                &context,
                SyntheticImageAttachment {
                    image_id,
                    source: SyntheticImageSource::Reference(source.to_string()),
                    mime,
                    label: label.to_string(),
                    description: description.to_string(),
                    extra: Value::Null,
                },
            )
            .await
        },
    );
    tool.is_readonly = true;
    tool.required_model_capabilities = ModelCapabilities::with_input_modality(ModelModality::Image);
    tool.examples.push(
        r#"{"source":"screenshots/page.png","label":"page_screenshot","description":"Inspect this screenshot"}"#.to_string(),
    );
    tool
}
