//! Lossless input capture and stateless SDK attachment preparation.
mod conversation;
pub mod document;
pub(crate) use conversation::original_media_text;
pub use conversation::{capture_user_content, prepare_documents, prepare_media, read_media_url};

use crate::storage::PrivateDir;
use crate::utils::AsPosixPath;
use anyhow::{Context, Result, bail};
use base64::Engine;
use rig_core::message::{
    AudioMediaType, DocumentMediaType, DocumentSourceKind, ImageMediaType, MimeType, Text,
    UserContent, VideoMediaType,
};
use std::path::Path;
use tokio::io::AsyncReadExt;
const SMALL_TEXT_FILE_BYTES: u64 = 1_000_000;

pub fn summarize_user_content(input: &[UserContent]) -> String {
    let mut text = Vec::new();
    let mut images = 0;
    let mut audio = 0;
    let mut videos = 0;
    let mut docs = 0;
    let mut tool_results = 0;
    for part in input.iter() {
        match part {
            UserContent::Text(Text { text: value, .. }) => {
                let value = value.trim();
                if !value.is_empty() {
                    text.push(value);
                }
            }
            UserContent::Image(_) => images += 1,
            UserContent::Audio(_) => audio += 1,
            UserContent::Video(_) => videos += 1,
            UserContent::Document(_) => docs += 1,
            UserContent::ToolResult(_) => tool_results += 1,
        }
    }
    let mut extras = Vec::new();
    if text.is_empty() {
        push_count(&mut extras, images, "image");
    }
    push_count(&mut extras, audio, "audio");
    push_count(&mut extras, videos, "video");
    push_count(&mut extras, docs, "file");
    push_count(&mut extras, tool_results, "tool result");
    let text = text.join(" ");
    match (text.is_empty(), extras.is_empty()) {
        (false, false) => format!("{} + {}", text, extras.join(" + ")),
        (false, true) => text,
        (true, false) => extras.join(" + "),
        (true, true) => String::new(),
    }
}

pub fn user_content_text(input: &[UserContent]) -> String {
    input
        .iter()
        .filter_map(|part| match part {
            UserContent::Text(Text { text, .. }) => {
                let text = text.trim();
                (!text.is_empty()).then(|| text.to_string())
            }
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub fn user_content_text_from_value(value: &serde_json::Value) -> Option<String> {
    let input = serde_json::from_value::<Vec<UserContent>>(value.clone()).ok()?;
    let text = user_content_text(&input);
    (!text.trim().is_empty()).then_some(text)
}

pub fn message_user_content_summary(message: &rig_core::message::Message) -> String {
    match message {
        rig_core::message::Message::User { content } => summarize_user_content(content),
        rig_core::message::Message::System { content } => content.clone(),
        rig_core::message::Message::Assistant(rig_core::message::AssistantMessage {
            content,
            ..
        }) => content
            .iter()
            .filter_map(|part| match part {
                rig_core::message::AssistantContent::Text(Text { text, .. }) => Some(text.clone()),
                rig_core::message::AssistantContent::Reasoning(reasoning) => {
                    Some(reasoning.text.clone())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

async fn is_small_text_source(path: &Path, mime: &str, size: u64) -> Result<bool> {
    if !is_text_mime(mime) || size > SMALL_TEXT_FILE_BYTES {
        return Ok(false);
    }
    Ok(read_text_file(path).await?.is_some())
}

async fn read_text_file(path: &Path) -> Result<Option<String>> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).await?;
    Ok(std::str::from_utf8(&bytes).ok().map(ToOwned::to_owned))
}

fn inlined_file_text(name: Option<&str>, mime: &str, text: &str) -> String {
    format!(
        "File: {}\nMIME: {}\n\n```text\n{}\n```",
        name.unwrap_or("(unnamed)"),
        mime,
        text
    )
}

fn file_reference_text(
    name: Option<&str>,
    mime: &str,
    reference: &str,
    size: Option<u64>,
) -> String {
    format!(
        "File reference:\n- name: {}\n- mime: {}\n- reference: {}\n- size: {}\n\nThe file is not inlined. Use tools if you need to inspect it.",
        name.unwrap_or("(unknown)"),
        mime,
        reference,
        size.map(|s| s.to_string())
            .unwrap_or_else(|| "(unknown)".into())
    )
}

fn push_count(items: &mut Vec<String>, count: usize, label: &str) {
    if count > 0 {
        items.push(format!(
            "{count} {label}{}",
            if count == 1 { "" } else { "s" }
        ));
    }
}

pub fn file_path_to_url(path: &Path) -> String {
    url::Url::from_file_path(path)
        .map(|url| url.to_string())
        .unwrap_or_else(|_| format!("file://{}", path.as_posix_path()))
}

pub fn infer_mime_type(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "wav" => "audio/wav",
        "mp3" => "audio/mp3",
        "aac" => "audio/aac",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "m4a" => "audio/m4a",
        "mp4" => "video/mp4",
        "mov" => "video/mov",
        "webm" => "video/webm",
        "avi" => "video/avi",
        "pdf" => "application/pdf",
        "md" | "markdown" => "text/markdown",
        "json" => "application/json",
        "yaml" | "yml" => "application/yaml",
        "toml" => "application/toml",
        "rs" | "txt" | "log" | "csv" | "ts" | "tsx" | "js" | "jsx" | "html" | "css" | "py"
        | "java" | "c" | "cpp" | "h" | "hpp" | "go" | "lua" | "sql" | "xml" => "text/plain",
        _ => "application/octet-stream",
    }
}

pub fn is_text_mime(mime_type: &str) -> bool {
    mime_type.starts_with("text/")
        || matches!(
            mime_type,
            "application/json" | "application/yaml" | "application/toml" | "application/xml"
        )
}

pub fn is_image_mime(mime_type: &str) -> bool {
    mime_type.starts_with("image/")
}

pub fn is_audio_mime(mime_type: &str) -> bool {
    mime_type.starts_with("audio/")
}

pub fn is_video_mime(mime_type: &str) -> bool {
    mime_type.starts_with("video/")
}

pub fn image_media_type(mime_type: &str) -> Option<ImageMediaType> {
    ImageMediaType::from_mime_type(mime_type)
}

pub fn audio_media_type(mime_type: &str) -> Option<AudioMediaType> {
    AudioMediaType::from_mime_type(mime_type)
}

pub fn video_media_type(mime_type: &str) -> Option<VideoMediaType> {
    VideoMediaType::from_mime_type(mime_type)
}

pub fn document_media_type(mime_type: &str) -> Option<DocumentMediaType> {
    DocumentMediaType::from_mime_type(mime_type)
}

pub fn detect_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF8") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn acceptance_preserves_all_user_text_and_captures_images_without_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let private = PrivateDir::new(temp.path().join("private"));
        let path = temp.path().join("image with space.png");
        tokio::fs::write(&path, b"image bytes").await.unwrap();
        let text = format!("  {}\n", "text".repeat(20_000));
        let captured = capture_user_content(
            vec![
                UserContent::text(&text),
                UserContent::image_url(file_path_to_url(&path), Some(ImageMediaType::PNG), None),
            ],
            &private,
            "run",
        )
        .await
        .unwrap();
        assert_eq!(captured.len(), 2);
        assert!(matches!(&captured[0],UserContent::Text(t) if t.text==text));
        assert!(
            matches!(&captured[1],UserContent::Image(image) if matches!(&image.data,DocumentSourceKind::Raw(bytes) if bytes==b"image bytes"))
        );
        assert!(
            !private.root().exists(),
            "no duplicate private attachment copies are needed"
        );
    }
    #[test]
    fn summary_preserves_text_and_counts_typed_attachments() {
        let input = vec![
            UserContent::text("hello"),
            UserContent::image_base64("cG5n", Some(ImageMediaType::PNG), None),
        ];
        assert_eq!(user_content_text(&input), "hello");
        assert_eq!(summarize_user_content(&input), "hello");
        assert_eq!(summarize_user_content(&input[1..]), "1 image");
    }
}
