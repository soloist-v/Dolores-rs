use crate::input::{
    ImageAttachmentMeta, file_path_to_url, image_media_type, infer_mime_type,
    materialize_user_content, render_image_attachment_meta,
};
use crate::tools::utils::registry::stringify_tool_value;
use crate::tools::{ToolHandlerOutput, ToolInvocationContext};
use crate::utils::AsPosixPath;
use anyhow::{Context, anyhow};
use rig_core::OneOrMany;
use rig_core::completion::Message;
use rig_core::message::{ImageDetail, ToolResultContent, UserContent};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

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
    Bytes { source: String, bytes: Vec<u8> },
}

pub(crate) async fn synthetic_image_tool_output(
    context: &ToolInvocationContext,
    attachment: SyntheticImageAttachment,
) -> anyhow::Result<ToolHandlerOutput> {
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
    let (source, meta_source, source_kind, source_note, image_content) = match source {
        SyntheticImageSource::Bytes { source, bytes } => {
            let image_content =
                UserContent::image_raw(bytes, Some(media_type), Some(ImageDetail::Auto));
            (
                source.clone(),
                source,
                Some("internal".to_string()),
                Some("Internal Dolores reference for metadata only; not a path or URL for view_image.".to_string()),
                image_content,
            )
        }
        SyntheticImageSource::Reference(source) => {
            let resolved_path =
                resolve_attachment_reference(&source, context.workspace_root.as_ref());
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
                Some("external".to_string()),
                None,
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
    let meta = if let Some(source_kind) = source_kind {
        meta.with_source_kind(source_kind)
    } else {
        meta
    };
    let meta = if let Some(source_note) = source_note {
        meta.with_source_note(source_note)
    } else {
        meta
    };
    let content = vec![
        UserContent::text(render_image_attachment_meta(&meta)),
        image_content,
    ];
    let content = materialize_user_content(content, &context.private_dir, &context.run_id)
        .await
        .with_context(|| {
            format!(
                "failed to materialize synthetic image attachment {}",
                image_id
            )
        })?;
    let content = OneOrMany::many(content)
        .map_err(|_| anyhow!("synthetic image message must contain content"))?;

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
        result: ToolResultContent::text(stringify_tool_value(&result)),
        messages: vec![Message::User { content }],
    })
}

fn resolve_attachment_reference(reference: &str, workspace_root: &Path) -> PathBuf {
    if is_http_url(reference) {
        return PathBuf::from(reference);
    }
    let without_scheme = reference.strip_prefix("file://").unwrap_or(reference);
    let path = PathBuf::from(without_scheme);
    if path.is_absolute() {
        path
    } else {
        workspace_root.join(&path)
    }
}

fn is_http_url(reference: &str) -> bool {
    reference.starts_with("http://") || reference.starts_with("https://")
}

pub(super) fn infer_image_mime(path_or_url: &str) -> &'static str {
    let path_without_query = path_or_url.split(['?', '#']).next().unwrap_or(path_or_url);
    let path_without_file_scheme = path_without_query
        .strip_prefix("file://")
        .unwrap_or(path_without_query);
    infer_mime_type(Path::new(path_without_file_scheme))
}
