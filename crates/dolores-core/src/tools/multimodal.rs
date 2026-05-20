use crate::input::{infer_mime_type, is_image_mime};
use crate::tools::ToolSpec;
use anyhow::bail;
use serde_json::{Value, json};
use std::path::Path;
use uuid::Uuid;

pub(crate) const SYNTHETIC_USER_ATTACHMENT_MARKER: &str = "dolores.synthetic_user_attachment.v1";
pub(crate) const SYNTHETIC_IMAGE_ATTACHMENT_KIND: &str = "image";

pub(crate) fn create_multimodal_context_tools() -> Vec<ToolSpec> {
    vec![view_image_tool()]
}

fn view_image_tool() -> ToolSpec {
    let mut tool = ToolSpec::new(
        "view_image",
        "Request visual inspection of an image. Provide a local path, file:// URL, or http(s) URL. The tool result is text metadata only; Dolores will inject the actual image into the next model request as a synthetic user observation. Use this when visual understanding is needed. Include a label so the image can be referenced later.",
        json!({
            "source": "string -- workspace-relative path, absolute local path, file:// URL, or http(s) image URL",
            "mime": "string optional -- image MIME type such as image/png or image/jpeg; inferred from source when omitted",
            "label": "string optional but recommended -- stable short name for the image, e.g. 'login_error_screenshot'",
            "description": "string optional -- why this image is being viewed or what should be inspected"
        }),
        move |args: Value| async move {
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
            Ok(json!({
                "type": SYNTHETIC_USER_ATTACHMENT_MARKER,
                "attachment_kind": SYNTHETIC_IMAGE_ATTACHMENT_KIND,
                "image_id": image_id,
                "source": source,
                "mime": mime,
                "label": label,
                "description": description,
                "status": "attached_to_next_model_request",
                "message": "Dolores will provide this image to the next model request as a synthetic user observation."
            }))
        },
    );
    tool.is_readonly = true;
    tool.examples.push(
        r#"{"source":"screenshots/page.png","label":"page_screenshot","description":"Inspect this screenshot"}"#.to_string(),
    );
    tool
}

fn infer_image_mime(path_or_url: &str) -> &'static str {
    let path_without_query = path_or_url.split(['?', '#']).next().unwrap_or(path_or_url);
    let path_without_file_scheme = path_without_query
        .strip_prefix("file://")
        .unwrap_or(path_without_query);
    infer_mime_type(Path::new(path_without_file_scheme))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn view_image_returns_synthetic_attachment_marker() {
        let tool = view_image_tool();
        let output = tool
            .run(json!({"source": "screenshots/page.png", "label": "page", "description": "page"}))
            .await
            .unwrap();
        assert_eq!(
            output["type"].as_str(),
            Some(SYNTHETIC_USER_ATTACHMENT_MARKER)
        );
        assert_eq!(
            output["attachment_kind"].as_str(),
            Some(SYNTHETIC_IMAGE_ATTACHMENT_KIND)
        );
        assert_eq!(output["mime"].as_str(), Some("image/png"));
        assert_eq!(output["label"].as_str(), Some("page"));
        assert_eq!(output["source"].as_str(), Some("screenshots/page.png"));
        assert!(output["image_id"].as_str().unwrap().len() > 8);
    }
}
