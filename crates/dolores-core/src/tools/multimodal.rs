use crate::context::{AgentContext, MAX_REVEALED_IMAGES_PER_TURN};
use crate::input::{
    ImageAttachmentMeta, file_path_to_url, image_media_type, infer_mime_type, is_image_mime,
    materialize_user_content, render_image_attachment_meta,
};
use crate::tools::{ToolHandlerOutput, ToolInvocationContext, ToolSpec};
use crate::utils::AsPosixPath;
use anyhow::{Context, Result, anyhow, bail};
use rig_core::OneOrMany;
use rig_core::message::{ImageDetail, Message, UserContent};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Mutex;
use uuid::Uuid;

pub(crate) fn create_multimodal_context_tools(context: Arc<Mutex<AgentContext>>) -> Vec<ToolSpec> {
    vec![
        view_image_tool(),
        reveal_image_tool(context.clone()),
        show_screen_tool(context.clone()),
        hide_screen_tool(context),
    ]
}

fn view_image_tool() -> ToolSpec {
    let mut tool = ToolSpec::new_with_context(
        "view_image",
        "Attach an external image for visual inspection. Provide only a real local path, file:// URL, or http(s) URL. Do not use this tool for Dolores image_id values or internal sources; use reveal_image for prior hidden images instead.",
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
    tool.examples.push(
        r#"{"source":"screenshots/page.png","label":"page_screenshot","description":"Inspect this screenshot"}"#.to_string(),
    );
    tool
}

fn reveal_image_tool(context: Arc<Mutex<AgentContext>>) -> ToolSpec {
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
    tool
}

fn show_screen_tool(context: Arc<Mutex<AgentContext>>) -> ToolSpec {
    let mut tool = ToolSpec::new(
        "show_screen",
        "Enable the live current screen observation slot. While enabled, each model context includes a fresh full-resolution desktop screenshot near the latest user or tool input, with metadata such as capture time, screen size, and mouse position. Use this for ongoing local computer inspection/control. Call hide_screen when visual context is no longer needed.",
        json!({}),
        move |_args: Value| {
            let context = context.clone();
            async move {
                context.lock().await.show_screen_observation();
                Ok(json!({
                    "status": "enabled",
                    "message": "Current screen observation is enabled. Fresh desktop screenshots are visible in the model context while enabled; call hide_screen when visual context is no longer needed."
                }))
            }
        },
    );
    tool.is_readonly = true;
    tool.examples.push(r#"{}"#.to_string());
    tool
}

fn hide_screen_tool(context: Arc<Mutex<AgentContext>>) -> ToolSpec {
    let mut tool = ToolSpec::new(
        "hide_screen",
        "Disable the live current screen observation slot. Use this when the current desktop image is no longer needed, to keep the model context smaller. No screen observation is injected while hidden; use show_screen to enable it again.",
        json!({}),
        move |_args: Value| {
            let context = context.clone();
            async move {
                context.lock().await.hide_screen_observation();
                Ok(json!({
                    "status": "hidden",
                    "message": "Current screen observation is hidden and will not be injected. Use show_screen if visual desktop context is needed again."
                }))
            }
        },
    );
    tool.is_readonly = true;
    tool.examples.push(r#"{}"#.to_string());
    tool
}

pub(crate) struct SyntheticImageAttachment {
    pub image_id: String,
    pub source: SyntheticImageSource,
    pub mime: String,
    pub label: String,
    pub description: String,
    pub extra: Value,
}

pub(crate) enum SyntheticImageSource {
    Reference(String),
}

pub(crate) async fn synthetic_image_tool_output(
    context: &ToolInvocationContext,
    attachment: SyntheticImageAttachment,
) -> Result<ToolHandlerOutput> {
    let SyntheticImageAttachment {
        image_id,
        source,
        mime,
        label,
        description,
        extra,
    } = attachment;
    let media_type =
        image_media_type(&mime).ok_or_else(|| anyhow!("unsupported image MIME type: {mime}"))?;
    let (source, meta_source, image_content) = match source {
        SyntheticImageSource::Reference(source) => {
            let resolved_path =
                resolve_attachment_reference(&source, context.workspace_root.as_deref());
            let source_url = if is_http_url(&source) {
                source.clone()
            } else {
                file_path_to_url(&resolved_path)
            };
            let meta_source = if is_http_url(&source) {
                source.clone()
            } else {
                resolved_path.as_posix_path()
            };
            (
                source,
                meta_source,
                UserContent::image_url(source_url, Some(media_type), Some(ImageDetail::Auto)),
            )
        }
    };
    let tool_name = if context.tool_name.trim().is_empty() {
        "tool"
    } else {
        &context.tool_name
    };
    let meta = ImageAttachmentMeta::new(image_id.clone(), label.clone(), mime.clone(), meta_source)
        .with_origin("tool")
        .with_tool_name(tool_name)
        .with_tool_call_id(context.tool_call_id.clone())
        .with_description(description.clone());
    let meta = meta.with_source_kind("external");
    let content = OneOrMany::many(vec![
        UserContent::text(render_image_attachment_meta(&meta)),
        image_content,
    ])
    .map_err(|_| anyhow!("synthetic image message must contain content"))?;
    let content = materialize_user_content(content, &context.private_dir, &context.run_id)
        .await
        .with_context(|| {
            format!(
                "failed to materialize synthetic image attachment {}",
                image_id
            )
        })?;

    let mut result = json!({
        "image_id": image_id,
        "source": source,
        "mime": mime,
        "label": label,
        "description": description,
        "status": "visible",
        "message": "Image is now visible to the model as a synthetic user observation."
    });
    if let Some(extra) = extra.as_object() {
        if let Some(result) = result.as_object_mut() {
            for (key, value) in extra {
                result.insert(key.clone(), value.clone());
            }
        }
    } else if !extra.is_null() {
        result["extra"] = extra;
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
    use crate::input::{normalize_image_content, parse_image_attachment_meta};
    use rig_core::message::{DocumentSourceKind, Image, ImageMediaType, Text};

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
        assert_eq!(value["status"].as_str(), Some("visible"));
        assert_eq!(
            value["message"].as_str(),
            Some("Image is now visible to the model as a synthetic user observation.")
        );
        assert_eq!(
            value["source"].as_str(),
            Some("https://example.com/page.png")
        );
        assert!(value["image_id"].as_str().unwrap().len() > 8);
        let messages = output.synthetic_user_messages();
        let Message::User { content } = &messages[0] else {
            panic!("expected synthetic user message")
        };
        let parts = content.iter().collect::<Vec<_>>();
        assert_eq!(parts.len(), 2);
        let meta = match parts[0] {
            UserContent::Text(Text { text }) => parse_image_attachment_meta(text).unwrap(),
            _ => panic!("expected image metadata"),
        };
        assert_eq!(meta.origin.as_deref(), Some("tool"));
        assert_eq!(meta.tool_name.as_deref(), Some("view_image"));
        assert_eq!(meta.tool_call_id.as_deref(), Some("call_1"));
        assert_eq!(meta.description.as_deref(), Some("page"));
        assert!(matches!(parts[1], UserContent::Image(_)));
    }

    #[tokio::test]
    async fn reveal_image_marks_known_history_image_for_next_request() {
        let image_message = Message::User {
            content: OneOrMany::many(normalize_image_content(vec![UserContent::Image(Image {
                data: DocumentSourceKind::Base64("abc".to_string()),
                media_type: Some(ImageMediaType::PNG),
                detail: Some(ImageDetail::Auto),
                additional_params: None,
            })]))
            .unwrap(),
        };
        let image_id = match &image_message {
            Message::User { content } => content
                .iter()
                .find_map(|part| match part {
                    UserContent::Text(Text { text }) => {
                        parse_image_attachment_meta(text).map(|meta| meta.image_id)
                    }
                    _ => None,
                })
                .unwrap(),
            _ => unreachable!(),
        };
        let mut context = AgentContext::new("sys", "id", vec![], Some(40));
        context.add_user_message(image_message).unwrap();
        context.push_message(Message::assistant("ok"));
        let context = Arc::new(Mutex::new(context));
        let tool = reveal_image_tool(context.clone());

        let output = tool.run(json!({ "image_ids": [image_id] })).await.unwrap();
        assert_eq!(output["accepted_count"].as_i64(), Some(1));

        let completion = context.lock().await.build_completion_input();
        let user_content = completion
            .history
            .iter()
            .find_map(|message| match message {
                Message::User { content } => Some(content),
                _ => None,
            })
            .unwrap();
        assert!(
            user_content
                .iter()
                .any(|part| matches!(part, UserContent::Image(_)))
        );
    }

    #[tokio::test]
    async fn reveal_image_ignores_more_than_three_ids() {
        let context = Arc::new(Mutex::new(AgentContext::new("sys", "id", vec![], Some(40))));
        let tool = reveal_image_tool(context);
        let output = tool
            .run(json!({ "image_ids": ["a", "b", "c", "d"] }))
            .await
            .unwrap();
        assert_eq!(output["accepted_count"].as_i64(), Some(0));
        assert_eq!(output["ignored_count"].as_i64(), Some(4));
    }

    #[tokio::test]
    async fn show_and_hide_screen_toggle_context_state() {
        let context = Arc::new(Mutex::new(AgentContext::new("sys", "id", vec![], Some(40))));

        let show = show_screen_tool(context.clone());
        let output = show.run(json!({})).await.unwrap();
        assert_eq!(output["status"].as_str(), Some("enabled"));
        assert!(context.lock().await.screen_observation_visible());

        let hide = hide_screen_tool(context.clone());
        let output = hide.run(json!({})).await.unwrap();
        assert_eq!(output["status"].as_str(), Some("hidden"));
        assert!(!context.lock().await.screen_observation_visible());
    }
}
