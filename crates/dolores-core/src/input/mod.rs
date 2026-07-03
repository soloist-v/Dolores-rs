use crate::storage::PrivateDir;
use crate::utils::AsPosixPath;
use anyhow::{bail, Context, Result};
use base64::Engine;
use rig_core::message::{
    Audio, AudioMediaType, Document, DocumentMediaType, DocumentSourceKind, Image, ImageDetail,
    ImageMediaType, MimeType, Text, UserContent, Video, VideoMediaType,
};
use rig_core::OneOrMany;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::io::AsyncReadExt;
use uuid::Uuid;

const SMALL_TEXT_FILE_BYTES: u64 = 1_000_000;
const LARGE_USER_INPUT_TEXT_CHARS: usize = 32_000;
pub const IMAGE_META_PREFIX: &str = "Image attachment:";
pub const IMAGE_PLACEHOLDER_PREFIX: &str = "Image content is hidden:";

pub async fn materialize_user_content(
    input: OneOrMany<UserContent>,
    private_dir: &PrivateDir,
    run_id: &str,
) -> Result<OneOrMany<UserContent>> {
    let attachment_dir = private_dir.creat_attachments_dir(run_id).await?;
    let input = normalize_image_content(input.into_iter().collect());
    let mut parts = Vec::new();
    for part in input {
        match materialize_part(part, &attachment_dir).await? {
            Some(part) => parts.push(part),
            None => {}
        }
    }
    let parts = normalize_image_content(parts);
    OneOrMany::many(parts).map_err(|_| anyhow::anyhow!("input must contain visible content"))
}

pub async fn externalize_large_user_input(
    input: OneOrMany<UserContent>,
    session_dir: &Path,
) -> Result<OneOrMany<UserContent>> {
    let parts = input.into_iter().collect::<Vec<_>>();
    let text_parts = parts
        .iter()
        .filter_map(normal_user_text)
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();
    let total_chars = text_parts
        .iter()
        .map(|text| text.chars().count())
        .sum::<usize>();
    if total_chars <= LARGE_USER_INPUT_TEXT_CHARS {
        return OneOrMany::many(parts)
            .map_err(|_| anyhow::anyhow!("input must contain visible content"));
    }

    let user_input_dir = session_dir.join("user_input");
    tokio::fs::create_dir_all(&user_input_dir).await?;
    let file_path = user_input_dir.join(format!("{}.txt", Uuid::new_v4().simple()));
    tokio::fs::write(&file_path, joined_user_text(&text_parts)).await?;
    let replacement = UserContent::text(large_user_input_prompt(&file_path));

    let mut replaced_text = false;
    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        if is_externalizable_text_part(&part) {
            if !replaced_text {
                out.push(replacement.clone());
                replaced_text = true;
            }
            continue;
        }
        out.push(part);
    }
    if !replaced_text {
        out.push(replacement);
    }

    OneOrMany::many(out).map_err(|_| anyhow::anyhow!("input must contain visible content"))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageAttachmentMeta {
    pub image_id: String,
    pub label: String,
    pub mime: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_note: Option<String>,
    #[serde(default = "default_image_meta_status")]
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl ImageAttachmentMeta {
    pub fn new(
        image_id: impl Into<String>,
        label: impl Into<String>,
        mime: impl Into<String>,
        source: impl Into<String>,
    ) -> Self {
        Self {
            image_id: image_id.into(),
            label: label.into(),
            mime: mime.into(),
            source: source.into(),
            source_kind: None,
            source_note: None,
            status: "visible".to_string(),
            origin: None,
            tool_name: None,
            tool_call_id: None,
            description: None,
        }
    }

    pub fn with_status(mut self, status: impl Into<String>) -> Self {
        self.status = status.into();
        self
    }

    pub fn with_origin(mut self, origin: impl Into<String>) -> Self {
        self.origin = Some(origin.into());
        self
    }

    pub fn with_tool_name(mut self, tool_name: impl Into<String>) -> Self {
        self.tool_name = Some(tool_name.into());
        self
    }

    pub fn with_tool_call_id(mut self, tool_call_id: impl Into<String>) -> Self {
        self.tool_call_id = Some(tool_call_id.into());
        self
    }

    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn with_source_kind(mut self, source_kind: impl Into<String>) -> Self {
        self.source_kind = Some(source_kind.into());
        self
    }

    pub fn with_source_note(mut self, source_note: impl Into<String>) -> Self {
        self.source_note = Some(source_note.into());
        self
    }
}

pub fn render_image_attachment_meta(meta: &ImageAttachmentMeta) -> String {
    format!(
        "{IMAGE_META_PREFIX}\n{}",
        serde_json::to_string(meta).unwrap_or_else(|_| "{}".to_string())
    )
}

fn default_image_meta_status() -> String {
    "visible".to_string()
}

pub fn render_image_placeholder(meta: &ImageAttachmentMeta) -> String {
    format!(
        "{IMAGE_PLACEHOLDER_PREFIX} image_id={}. The actual image bytes are omitted from this request. Use reveal_image with this image_id to view it again.",
        meta.image_id
    )
}

pub fn parse_image_attachment_meta(text: &str) -> Option<ImageAttachmentMeta> {
    let text = text.trim();
    let body = text.strip_prefix(IMAGE_META_PREFIX)?.trim();
    if body.starts_with('{') {
        return serde_json::from_str(body).ok();
    }
    parse_legacy_image_attachment_meta(text)
}

fn parse_legacy_image_attachment_meta(text: &str) -> Option<ImageAttachmentMeta> {
    let mut image_id = None;
    let mut label = None;
    let mut mime = None;
    let mut source = None;
    let mut source_kind = None;
    let mut source_note = None;
    let mut status = None;
    let mut origin = None;
    let mut tool_name = None;
    let mut tool_call_id = None;
    let mut description = None;
    for line in text.lines().skip(1) {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some(line) = line.strip_prefix("- ") else {
            continue;
        };
        let (key, value) = line.split_once(':')?;
        let value = value.trim().to_string();
        match key.trim() {
            "image_id" if !value.is_empty() => image_id = Some(value),
            "label" if !value.is_empty() => label = Some(value),
            "mime" if !value.is_empty() => mime = Some(value),
            "source" if !value.is_empty() => source = Some(value),
            "source_kind" if !value.is_empty() => source_kind = Some(value),
            "source_note" if !value.is_empty() => source_note = Some(value),
            "status" if !value.is_empty() => status = Some(value),
            "origin" if !value.is_empty() => origin = Some(value),
            "tool_name" if !value.is_empty() => tool_name = Some(value),
            "tool_call_id" if !value.is_empty() => tool_call_id = Some(value),
            "description" if !value.is_empty() => description = Some(value),
            _ => {}
        }
    }
    Some(ImageAttachmentMeta {
        image_id: image_id?,
        label: label.unwrap_or_else(|| "image".to_string()),
        mime: mime.unwrap_or_else(|| "image/png".to_string()),
        source: source.unwrap_or_else(|| "(unknown)".to_string()),
        source_kind,
        source_note,
        status: status.unwrap_or_else(|| "visible".to_string()),
        origin,
        tool_name,
        tool_call_id,
        description,
    })
}

pub fn is_image_meta_text(text: &str) -> bool {
    parse_image_attachment_meta(text).is_some()
}

pub fn is_image_placeholder_text(text: &str) -> bool {
    text.trim_start().starts_with(IMAGE_PLACEHOLDER_PREFIX)
}

pub fn normalize_image_content(parts: Vec<UserContent>) -> Vec<UserContent> {
    let mut normalized = Vec::with_capacity(parts.len());
    let mut image_count = 0usize;
    for part in parts {
        match part {
            UserContent::Image(image) => {
                image_count += 1;
                let existing_meta = normalized.last().and_then(|part| match part {
                    UserContent::Text(Text { text, .. }) => parse_image_attachment_meta(text),
                    _ => None,
                });
                if existing_meta.is_none() {
                    let meta = ImageAttachmentMeta::new(
                        Uuid::new_v4().simple().to_string(),
                        format!("image_{image_count}"),
                        image_mime(&image),
                        image_source_summary(&image.data),
                    );
                    normalized.push(UserContent::text(render_image_attachment_meta(&meta)));
                }
                normalized.push(UserContent::Image(image));
            }
            other => normalized.push(other),
        }
    }
    normalized
}

pub fn summarize_user_content(input: &OneOrMany<UserContent>) -> String {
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
                if !value.is_empty()
                    && !is_image_meta_text(value)
                    && !is_image_placeholder_text(value)
                {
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

pub fn user_content_text(input: &OneOrMany<UserContent>) -> String {
    input
        .iter()
        .filter_map(|part| match part {
            UserContent::Text(Text { text, .. }) => {
                let text = text.trim();
                (!text.is_empty() && !is_image_meta_text(text) && !is_image_placeholder_text(text))
                    .then(|| text.to_string())
            }
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub fn user_content_text_from_value(value: &serde_json::Value) -> Option<String> {
    let input = serde_json::from_value::<OneOrMany<UserContent>>(value.clone()).ok()?;
    let text = user_content_text(&input);
    (!text.trim().is_empty()).then_some(text)
}

fn normal_user_text(part: &UserContent) -> Option<&str> {
    let UserContent::Text(Text { text, .. }) = part else {
        return None;
    };
    let text = text.trim();
    (!text.is_empty() && !is_image_meta_text(text) && !is_image_placeholder_text(text))
        .then_some(text)
}

fn is_externalizable_text_part(part: &UserContent) -> bool {
    normal_user_text(part).is_some()
}

fn joined_user_text(text_parts: &[String]) -> String {
    if text_parts.len() == 1 {
        return format!("{}\n", text_parts[0]);
    }

    let mut out = String::new();
    for (index, text) in text_parts.iter().enumerate() {
        out.push_str(&format!("----- user text part {} -----\n", index + 1));
        out.push_str(text);
        out.push_str("\n\n");
    }
    out
}

fn large_user_input_prompt(file_path: &Path) -> String {
    format!(
        "The user's text input was too large and has been saved to:\n\n{}\n\nRead that file to understand the full request/content, then complete the user's task. If the file is long or requires focused analysis, consider using one or more subagents to inspect, summarize, or work on relevant parts while keeping the main context clean.",
        file_path.as_posix_path()
    )
}

pub fn message_user_content_summary(message: &rig_core::message::Message) -> String {
    match message {
        rig_core::message::Message::User { content } => summarize_user_content(content),
        rig_core::message::Message::System { content } => content.clone(),
        rig_core::message::Message::Assistant { content, .. } => content
            .iter()
            .filter_map(|part| match part {
                rig_core::message::AssistantContent::Text(Text { text, .. }) => Some(text.clone()),
                rig_core::message::AssistantContent::Reasoning(reasoning) => {
                    Some(reasoning.display_text())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

async fn materialize_part(part: UserContent, attachment_dir: &Path) -> Result<Option<UserContent>> {
    match part {
        UserContent::Text(Text { text, .. }) => {
            let text = text.trim().to_string();
            Ok((!text.is_empty()).then(|| UserContent::text(text)))
        }
        UserContent::ToolResult(result) => Ok(Some(UserContent::ToolResult(result))),
        UserContent::Image(image) => Ok(Some(UserContent::Image(
            materialize_image(image, attachment_dir).await?,
        ))),
        UserContent::Audio(audio) => Ok(Some(UserContent::Audio(
            materialize_audio(audio, attachment_dir).await?,
        ))),
        UserContent::Video(video) => Ok(Some(UserContent::Video(
            materialize_video(video, attachment_dir).await?,
        ))),
        UserContent::Document(document) => materialize_document(document, attachment_dir).await,
    }
}

async fn materialize_image(mut image: Image, attachment_dir: &Path) -> Result<Image> {
    let media_type = image
        .media_type
        .clone()
        .or_else(|| Some(ImageMediaType::PNG));
    image.data = materialize_media_source(
        image.data,
        attachment_dir,
        media_type.as_ref().map(MimeType::to_mime_type),
        "image",
    )
    .await?;
    image.media_type = media_type;
    if image.detail.is_none() {
        image.detail = Some(ImageDetail::Auto);
    }
    Ok(image)
}

async fn materialize_audio(mut audio: Audio, attachment_dir: &Path) -> Result<Audio> {
    let media_type = audio
        .media_type
        .clone()
        .or_else(|| Some(AudioMediaType::WAV));
    audio.data = materialize_media_source(
        audio.data,
        attachment_dir,
        media_type.as_ref().map(MimeType::to_mime_type),
        "audio",
    )
    .await?;
    audio.media_type = media_type;
    Ok(audio)
}

async fn materialize_video(mut video: Video, attachment_dir: &Path) -> Result<Video> {
    let media_type = video
        .media_type
        .clone()
        .or_else(|| Some(VideoMediaType::MP4));
    video.data = materialize_media_source(
        video.data,
        attachment_dir,
        media_type.as_ref().map(MimeType::to_mime_type),
        "video",
    )
    .await?;
    video.media_type = media_type;
    Ok(video)
}

async fn materialize_document(
    mut document: Document,
    attachment_dir: &Path,
) -> Result<Option<UserContent>> {
    let mime = document
        .media_type
        .as_ref()
        .map(MimeType::to_mime_type)
        .unwrap_or("application/octet-stream");
    match materialize_document_source(document.data, attachment_dir, mime).await? {
        DocumentMaterialization::InlineText(text) => Ok(Some(UserContent::text(text))),
        DocumentMaterialization::Reference(text) => Ok(Some(UserContent::text(text))),
        DocumentMaterialization::DocumentSource(source) => {
            document.data = source;
            Ok(Some(UserContent::Document(document)))
        }
    }
}

enum DocumentMaterialization {
    InlineText(String),
    Reference(String),
    DocumentSource(DocumentSourceKind),
}

async fn materialize_document_source(
    source: DocumentSourceKind,
    attachment_dir: &Path,
    mime: &str,
) -> Result<DocumentMaterialization> {
    match source {
        DocumentSourceKind::Url(url) if is_file_url(&url) => {
            let source = file_url_to_path(&url)?;
            let materialized = copy_local_file(&source, attachment_dir, None).await?;
            if is_small_text_source(&materialized.attachment_path, mime, materialized.size).await? {
                if let Some(text) = read_text_file(&materialized.attachment_path).await? {
                    return Ok(DocumentMaterialization::InlineText(inlined_file_text(
                        materialized.name.as_deref(),
                        mime,
                        &text,
                    )));
                }
            }
            Ok(DocumentMaterialization::Reference(file_reference_text(
                materialized.name.as_deref(),
                mime,
                &materialized.reference,
                Some(materialized.size),
            )))
        }
        DocumentSourceKind::Raw(bytes) => {
            let materialized =
                write_bytes_to_attachment(&bytes, attachment_dir, "input.bin").await?;
            if is_small_text_source(&materialized.attachment_path, mime, materialized.size).await? {
                if let Some(text) = read_text_file(&materialized.attachment_path).await? {
                    return Ok(DocumentMaterialization::InlineText(inlined_file_text(
                        materialized.name.as_deref(),
                        mime,
                        &text,
                    )));
                }
            }
            Ok(DocumentMaterialization::Reference(file_reference_text(
                materialized.name.as_deref(),
                mime,
                &materialized.reference,
                Some(materialized.size),
            )))
        }
        DocumentSourceKind::Url(url) => Ok(DocumentMaterialization::DocumentSource(
            DocumentSourceKind::Url(url),
        )),
        DocumentSourceKind::String(text) => Ok(DocumentMaterialization::InlineText(
            inlined_file_text(None, mime, &text),
        )),
        other => Ok(DocumentMaterialization::DocumentSource(other)),
    }
}

async fn materialize_media_source(
    source: DocumentSourceKind,
    attachment_dir: &Path,
    mime: Option<&str>,
    prefix: &str,
) -> Result<DocumentSourceKind> {
    match source {
        DocumentSourceKind::Url(url) if is_file_url(&url) => {
            let source = file_url_to_path(&url)?;
            let materialized = copy_local_file(&source, attachment_dir, None).await?;
            let bytes = tokio::fs::read(&materialized.attachment_path).await?;
            Ok(DocumentSourceKind::Base64(
                base64::engine::general_purpose::STANDARD.encode(bytes),
            ))
        }
        DocumentSourceKind::Raw(bytes) => {
            let file_name = match mime.and_then(extension_for_mime) {
                Some(ext) => format!("{prefix}.{ext}"),
                None => format!("{prefix}.bin"),
            };
            let _ = write_bytes_to_attachment(&bytes, attachment_dir, &file_name).await?;
            Ok(DocumentSourceKind::Base64(
                base64::engine::general_purpose::STANDARD.encode(bytes),
            ))
        }
        other => Ok(other),
    }
}

struct MaterializedFile {
    attachment_path: PathBuf,
    reference: String,
    name: Option<String>,
    size: u64,
}

async fn copy_local_file(
    source: &Path,
    attachment_dir: &Path,
    preferred_name: Option<&str>,
) -> Result<MaterializedFile> {
    let original = source
        .canonicalize()
        .with_context(|| format!("failed to resolve input file {}", source.display()))?;
    let metadata = tokio::fs::metadata(&original).await?;
    if !metadata.is_file() {
        bail!("input attachment must be a file: {}", original.display());
    }
    let file_name = preferred_name
        .map(ToOwned::to_owned)
        .or_else(|| file_name(&original))
        .unwrap_or_else(|| "attachment".into());
    let attachment_path = attachment_dir.join(unique_attachment_name(&file_name));
    tokio::fs::copy(&original, &attachment_path).await?;
    Ok(MaterializedFile {
        attachment_path,
        reference: original.as_posix_path(),
        name: Some(file_name),
        size: metadata.len(),
    })
}

async fn write_bytes_to_attachment(
    bytes: &[u8],
    attachment_dir: &Path,
    file_name: &str,
) -> Result<MaterializedFile> {
    let attachment_path = attachment_dir.join(unique_attachment_name(file_name));
    tokio::fs::write(&attachment_path, bytes).await?;
    Ok(MaterializedFile {
        attachment_path: attachment_path.clone(),
        reference: attachment_path.as_posix_path(),
        name: Some(file_name.to_string()),
        size: bytes.len() as u64,
    })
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

pub fn image_mime(image: &Image) -> String {
    image
        .media_type
        .as_ref()
        .map(MimeType::to_mime_type)
        .unwrap_or("image/png")
        .to_string()
}

pub fn image_source_summary(source: &DocumentSourceKind) -> String {
    match source {
        DocumentSourceKind::Url(url) => url.clone(),
        DocumentSourceKind::Base64(data) if data.starts_with("data:") => "data-url".to_string(),
        DocumentSourceKind::Base64(data) => format!("base64:{} bytes", data.len()),
        DocumentSourceKind::FileId(id) => format!("file_id:{id}"),
        DocumentSourceKind::Raw(bytes) => format!("raw:{} bytes", bytes.len()),
        DocumentSourceKind::String(text) => format!("string:{} chars", text.chars().count()),
        DocumentSourceKind::Unknown => "(unknown)".to_string(),
        _ => "(unknown)".to_string(),
    }
}

pub fn file_path_to_url(path: &Path) -> String {
    format!("file://{}", path.as_posix_path())
}

fn file_url_to_path(url: &str) -> Result<PathBuf> {
    let Some(path) = url.strip_prefix("file://") else {
        bail!("not a file URL: {url}");
    };
    Ok(PathBuf::from(path))
}

fn is_file_url(url: &str) -> bool {
    url.starts_with("file://")
}

fn unique_attachment_name(file_name: &str) -> String {
    format!(
        "{}-{}",
        Uuid::new_v4().simple(),
        sanitize_file_name(file_name)
    )
}

fn file_name(path: &Path) -> Option<String> {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(ToOwned::to_owned)
}

fn sanitize_file_name(name: &str) -> String {
    let sanitized = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect::<String>();
    if sanitized.is_empty() {
        "attachment".to_string()
    } else {
        sanitized
    }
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

fn extension_for_mime(mime_type: &str) -> Option<&'static str> {
    Some(match mime_type {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "audio/wav" => "wav",
        "audio/mp3" => "mp3",
        "audio/aac" => "aac",
        "audio/ogg" => "ogg",
        "audio/flac" => "flac",
        "audio/m4a" => "m4a",
        "video/mp4" => "mp4",
        "video/mov" => "mov",
        "video/webm" => "webm",
        "video/avi" => "avi",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn materializes_text_file_inside_workspace_as_text() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        let private = tmp.path().join("private");
        let private = PrivateDir::new(private);
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let file = workspace.join("note.txt");
        tokio::fs::write(&file, "hello").await.unwrap();

        let input = OneOrMany::one(UserContent::document_url(
            file_path_to_url(&file),
            Some(DocumentMediaType::TXT),
        ));
        let materialized = materialize_user_content(input, &private, "run")
            .await
            .unwrap();
        assert!(matches!(
            materialized.first_ref(),
            UserContent::Text(Text { text, .. }) if text.contains("hello")
        ));
    }

    #[tokio::test]
    async fn materializes_attachment_outside_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let private = tmp.path().join("private");
        let private = PrivateDir::new(private);
        let file = tmp.path().join("outside.png");
        tokio::fs::write(&file, "hello").await.unwrap();
        let input = OneOrMany::one(UserContent::image_url(
            file_path_to_url(&file),
            Some(ImageMediaType::PNG),
            Some(ImageDetail::Auto),
        ));
        let materialized = materialize_user_content(input, &private, "run")
            .await
            .unwrap();
        assert!(matches!(
            materialized.iter().nth(1).unwrap(),
            UserContent::Image(Image {
                data: DocumentSourceKind::Base64(_),
                ..
            })
        ));
    }

    #[tokio::test]
    async fn binary_file_becomes_reference() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        let private = tmp.path().join("private");
        let private = PrivateDir::new(private);
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let file = workspace.join("blob.bin");
        tokio::fs::write(&file, [0xff, 0x00, 0x01]).await.unwrap();
        let input = OneOrMany::one(UserContent::document_url(file_path_to_url(&file), None));
        let materialized = materialize_user_content(input, &private, "run")
            .await
            .unwrap();
        assert!(matches!(
            materialized.first_ref(),
            UserContent::Text(Text { text, .. }) if text.contains("blob.bin")
        ));
    }

    #[tokio::test]
    async fn url_media_keeps_url_reference() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        let private = tmp.path().join("private");
        let private = PrivateDir::new(private);
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let input = OneOrMany::one(UserContent::audio_url(
            "https://example.com/a.wav",
            Some(AudioMediaType::WAV),
        ));
        let materialized = materialize_user_content(input, &private, "run")
            .await
            .unwrap();
        assert!(matches!(
            materialized.first_ref(),
            UserContent::Audio(Audio { data: DocumentSourceKind::Url(url), .. }) if url == "https://example.com/a.wav"
        ));
    }

    #[tokio::test]
    async fn small_user_input_is_not_externalized() {
        let tmp = tempfile::tempdir().unwrap();
        let input = OneOrMany::one(UserContent::text("hello"));

        let prepared = externalize_large_user_input(input, tmp.path())
            .await
            .unwrap();

        assert!(matches!(
            prepared.first_ref(),
            UserContent::Text(Text { text, .. }) if text == "hello"
        ));
        assert!(!tmp.path().join("user_input").exists());
    }

    #[tokio::test]
    async fn large_user_input_is_saved_to_session_file() {
        let tmp = tempfile::tempdir().unwrap();
        let large = "x".repeat(LARGE_USER_INPUT_TEXT_CHARS + 1);
        let input = OneOrMany::one(UserContent::text(large.clone()));

        let prepared = externalize_large_user_input(input, tmp.path())
            .await
            .unwrap();

        let prompt = match prepared.first_ref() {
            UserContent::Text(Text { text, .. }) => text,
            _ => panic!("expected replacement prompt"),
        };
        assert!(prompt.contains("user_input/") || prompt.contains("user_input\\"));
        assert!(prompt.contains("Read that file"));
        assert!(prompt.contains("subagents"));

        let mut entries = tokio::fs::read_dir(tmp.path().join("user_input"))
            .await
            .unwrap();
        let entry = entries.next_entry().await.unwrap().unwrap();
        assert!(entries.next_entry().await.unwrap().is_none());
        let saved = tokio::fs::read_to_string(entry.path()).await.unwrap();
        assert_eq!(saved, format!("{large}\n"));
    }

    #[tokio::test]
    async fn large_user_input_preserves_image_parts() {
        let tmp = tempfile::tempdir().unwrap();
        let meta = ImageAttachmentMeta::new("img-1", "screen", "image/png", "file:///x.png");
        let meta_text = render_image_attachment_meta(&meta);
        let large = "x".repeat(LARGE_USER_INPUT_TEXT_CHARS + 1);
        let input = OneOrMany::many(vec![
            UserContent::text(meta_text.clone()),
            UserContent::text(large.clone()),
            UserContent::image_url("https://example.com/x.png", Some(ImageMediaType::PNG), None),
        ])
        .unwrap();

        let prepared = externalize_large_user_input(input, tmp.path())
            .await
            .unwrap();
        let parts = prepared.iter().collect::<Vec<_>>();

        assert_eq!(parts.len(), 3);
        assert!(matches!(
            parts[0],
            UserContent::Text(Text { text, .. }) if text == &meta_text
        ));
        assert!(matches!(
            parts[1],
            UserContent::Text(Text { text, .. }) if text.contains("Read that file")
        ));
        assert!(matches!(parts[2], UserContent::Image(_)));

        let mut entries = tokio::fs::read_dir(tmp.path().join("user_input"))
            .await
            .unwrap();
        let entry = entries.next_entry().await.unwrap().unwrap();
        let saved = tokio::fs::read_to_string(entry.path()).await.unwrap();
        assert_eq!(saved, format!("{large}\n"));
    }

    #[tokio::test]
    async fn image_input_gets_standard_meta_before_image() {
        let tmp = tempfile::tempdir().unwrap();
        let private = tmp.path().join("private");
        let private = PrivateDir::new(private);
        let input = OneOrMany::many(vec![
            UserContent::text("look at this"),
            UserContent::image_url(
                "https://example.com/a.png",
                Some(ImageMediaType::PNG),
                Some(ImageDetail::Auto),
            ),
        ])
        .unwrap();

        let materialized = materialize_user_content(input, &private, "run")
            .await
            .unwrap();
        let parts = materialized.iter().collect::<Vec<_>>();
        assert_eq!(parts.len(), 3);
        assert!(matches!(parts[0], UserContent::Text(Text { text, .. }) if text == "look at this"));
        assert!(
            matches!(parts[1], UserContent::Text(Text { text, .. }) if parse_image_attachment_meta(text).is_some())
        );
        assert!(matches!(parts[2], UserContent::Image(_)));
    }

    #[tokio::test]
    async fn existing_image_meta_is_reused_without_duplicate() {
        let tmp = tempfile::tempdir().unwrap();
        let private = tmp.path().join("private");
        let private = PrivateDir::new(private);
        let meta = ImageAttachmentMeta::new(
            "img-fixed",
            "fixed",
            "image/png",
            "https://example.com/a.png",
        );
        let input = OneOrMany::many(vec![
            UserContent::text(render_image_attachment_meta(&meta)),
            UserContent::image_url(
                "https://example.com/a.png",
                Some(ImageMediaType::PNG),
                Some(ImageDetail::Auto),
            ),
        ])
        .unwrap();

        let materialized = materialize_user_content(input, &private, "run")
            .await
            .unwrap();
        let metas = materialized
            .iter()
            .filter(|part| matches!(part, UserContent::Text(Text { text, .. }) if parse_image_attachment_meta(text).is_some()))
            .count();
        assert_eq!(metas, 1);
        assert_eq!(
            parse_image_attachment_meta(match materialized.first_ref() {
                UserContent::Text(Text { text, .. }) => text,
                _ => panic!("expected meta text"),
            })
            .unwrap()
            .image_id,
            "img-fixed"
        );
    }

    #[test]
    fn image_meta_is_rendered_as_json_after_prefix() {
        let meta =
            ImageAttachmentMeta::new("img-json", "screen", "image/png", "file:///tmp/a:b.png")
                .with_origin("tool")
                .with_tool_name("view_image")
                .with_tool_call_id("call:1")
                .with_description("inspect:\nwindow");

        let rendered = render_image_attachment_meta(&meta);
        let json = rendered.strip_prefix(IMAGE_META_PREFIX).unwrap().trim();
        assert!(json.starts_with('{'));
        let parsed = parse_image_attachment_meta(&rendered).unwrap();
        assert_eq!(parsed.image_id, "img-json");
        assert_eq!(parsed.source, "file:///tmp/a:b.png");
        assert_eq!(parsed.tool_call_id.as_deref(), Some("call:1"));
        assert_eq!(parsed.description.as_deref(), Some("inspect:\nwindow"));
    }

    #[test]
    fn user_text_and_summary_ignore_image_meta() {
        let meta = ImageAttachmentMeta::new("img-1", "screen", "image/png", "file:///x.png");
        let input = OneOrMany::many(vec![
            UserContent::text("inspect this"),
            UserContent::text(render_image_attachment_meta(&meta)),
            UserContent::image_url("https://example.com/x.png", Some(ImageMediaType::PNG), None),
        ])
        .unwrap();

        assert_eq!(user_content_text(&input), "inspect this");
        assert_eq!(summarize_user_content(&input), "inspect this");
    }
}
