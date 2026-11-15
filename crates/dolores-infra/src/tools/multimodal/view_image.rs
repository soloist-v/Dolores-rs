use super::attachment::{ImageAttachment, ImageSource, image_tool_output, infer_image_mime};
use crate::input::is_image_mime;
use crate::model::{ModelCapabilities, ModelModality};
use crate::tools::core::error::ToolError;
use crate::tools::{Invocation, SideEffect, ToolOutput, ToolSchema};
use async_trait::async_trait;
use serde_json::{Value, json};

pub(super) fn make() -> crate::tools::Tool {
    (ViewImage).into_tool()
}

struct ViewImage;

impl ViewImage {
    pub(crate) fn into_tool(self) -> crate::tools::Tool {
        let name = ({ "view_image" }).to_string();
        let schema = {
            ToolSchema {
            name: name.as_str().to_string(),
            description: "Read an image as a new visual observation. Provide a current-session file_id (including images in older context epochs) or an explicit local path, file:// URL, or http(s) URL.".to_string(),
            parameters: json!({
            "file_id": "string optional -- current-session content-addressed file identity; exclusive with source",
            "source": "string optional -- workspace-relative path, absolute local path, file:// URL, or http(s) image URL",
            "mime": "string optional -- image MIME type such as image/png or image/jpeg; inferred from source when omitted",
            "label": "string optional but recommended -- stable short name for the image, e.g. 'login_error_screenshot'",
            "description": "string optional -- why this image is being viewed or what should be inspected"
            }),
            strict: None,
        }
        };
        let mut metadata = crate::tools::ToolMetadata::new(schema, "multimodal");
        metadata.policy.parallel_safe = true;
        metadata.policy.side_effect = SideEffect::Read;
        metadata.emoji = "🖼";
        metadata.required_capabilities =
            ModelCapabilities::with_input_modality(ModelModality::Image);
        crate::tools::Tool::client(metadata, self)
    }
}

#[async_trait]
impl crate::tools::ToolExecutor for ViewImage {
    async fn execute(&self, args: Value, context: &Invocation) -> Result<ToolOutput, ToolError> {
        let file_id = args.get("file_id").and_then(Value::as_str);
        let external = args
            .get("source")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if file_id.is_some() == external.is_some() {
            return Err(ToolError::other("provide exactly one of file_id or source"));
        }
        let (source, stored_mime) = if let Some(id) = file_id {
            let session = context.scope.session()?;
            let (mime, _) =
                crate::storage::conversation::resources::public_resource(session.read_pool(), id)
                    .await?;
            let path = crate::storage::conversation::resources::path_on(
                &mut *session
                    .read_pool()
                    .acquire()
                    .await
                    .map_err(anyhow::Error::from)?,
                id,
            )
            .await?;
            (crate::input::file_path_to_url(&path), Some(mime))
        } else {
            (external.unwrap().to_owned(), None)
        };
        let source = source.as_str();
        let mime = args
            .get("mime")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .or(stored_mime)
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
        Ok(image_tool_output(
            context,
            ImageAttachment {
                source: ImageSource::Reference(source.to_string()),
                mime,
                label: label.to_string(),
                description: description.to_string(),
                extra: Value::Null,
            },
        )
        .await?)
    }
}
