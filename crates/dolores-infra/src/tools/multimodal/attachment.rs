//! A typed image observation, shared by desktop capture and view_image.
use crate::input::{image_media_type, infer_mime_type};
use crate::tools::{Invocation, ToolOutput};
use anyhow::{Context, Result};
use rig_core::message::{ImageDetail, ToolResultContent};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub struct ImageAttachment {
    pub source: ImageSource,
    pub mime: String,
    pub label: String,
    pub description: String,
    pub extra: Value,
}
pub enum ImageSource {
    Reference(String),
    Bytes { bytes: Vec<u8> },
}
pub async fn image_tool_output(
    context: &Invocation,
    attachment: ImageAttachment,
) -> Result<ToolOutput> {
    let ImageAttachment {
        source,
        mime,
        label,
        description,
        extra,
        ..
    } = attachment;
    let bytes = match source {
        ImageSource::Bytes { bytes, .. } => bytes,
        ImageSource::Reference(reference) => {
            let url = if reference.starts_with("http://")
                || reference.starts_with("https://")
                || reference.starts_with("file://")
            {
                reference
            } else {
                let path = PathBuf::from(reference);
                crate::input::file_path_to_url(&if path.is_absolute() {
                    path
                } else {
                    context.workspace_root.join(path)
                })
            };
            crate::input::read_media_url(&url).await?
        }
    };
    let media = image_media_type(&mime).context("unsupported image MIME type")?;
    let id = blake3::hash(&bytes).to_hex().to_string();
    Ok(ToolOutput::Content(vec![
        ToolResultContent::json(
            json!({"file_id":id,"mime":mime,"label":label,"description":description,"extra":extra}),
        ),
        ToolResultContent::image_raw(bytes, Some(media), Some(ImageDetail::Auto)),
    ]))
}
pub(super) fn infer_image_mime(source: &str) -> &'static str {
    infer_mime_type(Path::new(source.split(['?', '#']).next().unwrap_or(source)))
}
