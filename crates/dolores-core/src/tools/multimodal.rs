use crate::input::{
    file_path_to_url, image_media_type, infer_mime_type, is_image_mime, materialize_user_content,
};
use crate::tools::{ToolHandlerOutput, ToolInvocationContext, ToolSpec};
use crate::utils::AsPosixPath;
use anyhow::{Context, Result, anyhow, bail};
use rig_core::OneOrMany;
use rig_core::message::{ImageDetail, Message, UserContent};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub(crate) fn create_multimodal_context_tools() -> Vec<ToolSpec> {
    vec![view_image_tool()]
}

fn view_image_tool() -> ToolSpec {
    let mut tool = ToolSpec::new_with_context(
        "view_image",
        "Request visual inspection of an image. Provide a local path, file:// URL, or http(s) URL. The tool result is text metadata only; Dolores will inject the actual image into the next model request as a synthetic user observation. Use this when visual understanding is needed. Include a label so the image can be referenced later.",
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
                    source: source.to_string(),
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
    tool.examples.push(
        r#"{"source":"screenshots/page.png","label":"page_screenshot","description":"Inspect this screenshot"}"#.to_string(),
    );
    tool
}

pub(crate) struct SyntheticImageAttachment {
    pub image_id: String,
    pub source: String,
    pub mime: String,
    pub label: String,
    pub description: String,
    pub extra: Value,
}

pub(crate) async fn synthetic_image_tool_output(
    context: &ToolInvocationContext,
    attachment: SyntheticImageAttachment,
) -> Result<ToolHandlerOutput> {
    let media_type = image_media_type(&attachment.mime)
        .ok_or_else(|| anyhow!("unsupported image MIME type: {}", attachment.mime))?;
    let resolved_path =
        resolve_attachment_reference(&attachment.source, context.workspace_root.as_deref());
    let source_url = if is_http_url(&attachment.source) {
        attachment.source.clone()
    } else {
        file_path_to_url(&resolved_path)
    };
    let tool_name = if context.tool_name.trim().is_empty() {
        "tool"
    } else {
        &context.tool_name
    };
    let text = format!(
        "Synthetic image attachment from tool `{tool_name}`.\n\
         - tool_call_id: {}\n\
         - image_id: {}\n\
         - label: {}\n\
         - image_source: {}\n\
         - resolved_path: {}\n\
         - mime: {}\n\
         - description: {}\n\n\
         Use image_id `{}` or label `{}` when referring to this image.",
        context.tool_call_id,
        attachment.image_id,
        attachment.label,
        attachment.source,
        resolved_path.as_posix_path(),
        attachment.mime,
        attachment.description,
        attachment.image_id,
        attachment.label,
    );
    let content = OneOrMany::many(vec![
        UserContent::text(text),
        UserContent::image_url(source_url, Some(media_type), Some(ImageDetail::Auto)),
    ])
    .map_err(|_| anyhow!("synthetic image message must contain content"))?;
    let content = materialize_user_content(content, &context.private_dir, &context.run_id)
        .await
        .with_context(|| {
            format!(
                "failed to materialize synthetic image attachment {}",
                attachment.image_id
            )
        })?;

    let mut result = json!({
        "image_id": attachment.image_id,
        "source": attachment.source,
        "mime": attachment.mime,
        "label": attachment.label,
        "description": attachment.description,
        "status": "attached_to_next_model_request",
        "message": "Dolores will provide this image to the next model request as a synthetic user observation."
    });
    if let Some(extra) = attachment.extra.as_object() {
        if let Some(result) = result.as_object_mut() {
            for (key, value) in extra {
                result.insert(key.clone(), value.clone());
            }
        }
    } else if !attachment.extra.is_null() {
        result["extra"] = attachment.extra;
    }

    Ok(ToolHandlerOutput::WithSyntheticUserMessages {
        result,
        messages: vec![Message::User { content }],
    })
}

fn resolve_attachment_reference(reference: &str, workspace_root: Option<&Path>) -> PathBuf {
    if is_http_url(reference) {
        return PathBuf::from(reference);
    }
    let without_scheme = reference.strip_prefix("file://").unwrap_or(reference);
    let path = PathBuf::from(without_scheme);
    if path.is_absolute() {
        path
    } else {
        workspace_root.map(|root| root.join(&path)).unwrap_or(path)
    }
}

fn is_http_url(reference: &str) -> bool {
    reference.starts_with("http://") || reference.starts_with("https://")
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
    async fn view_image_returns_synthetic_user_message_output() {
        let temp = tempfile::tempdir().unwrap();
        let tool = view_image_tool();
        let output = tool
            .run_with_context(
                ToolInvocationContext {
                    tool_call_id: "call_1".to_string(),
                    tool_name: "view_image".to_string(),
                    run_id: "run_1".to_string(),
                    workspace_root: None,
                    private_dir: temp.path().to_path_buf(),
                },
                json!({
                    "source": "https://example.com/page.png",
                    "label": "page",
                    "description": "page",
                }),
            )
            .await
            .unwrap();
        assert_eq!(output.synthetic_user_messages().len(), 1);
        let value = output.result_value();
        assert_eq!(value["mime"].as_str(), Some("image/png"));
        assert_eq!(value["label"].as_str(), Some("page"));
        assert_eq!(
            value["source"].as_str(),
            Some("https://example.com/page.png")
        );
        assert!(value["image_id"].as_str().unwrap().len() > 8);
    }
}
