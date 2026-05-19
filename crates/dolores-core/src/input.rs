use crate::utils::AsPosixPath;
use anyhow::{Context, Result, bail};
use base64::Engine;
use rig_core::OneOrMany;
use rig_core::message::{
    Audio, AudioMediaType, Document, DocumentMediaType, DocumentSourceKind, Image, ImageDetail,
    ImageMediaType, MimeType, Text, UserContent, Video, VideoMediaType,
};
use std::path::{Path, PathBuf};
use tokio::io::AsyncReadExt;
use uuid::Uuid;

const SMALL_TEXT_FILE_BYTES: u64 = 1_000_000;

pub async fn materialize_user_content(
    input: OneOrMany<UserContent>,
    workspace: &Path,
    private_dir: &Path,
    run_id: &str,
) -> Result<OneOrMany<UserContent>> {
    let workspace = workspace
        .canonicalize()
        .with_context(|| format!("failed to resolve workspace {}", workspace.display()))?;
    let attachment_dir = private_dir.join("attachments").join(run_id);
    tokio::fs::create_dir_all(&attachment_dir).await?;

    let mut parts = Vec::new();
    for part in input {
        match materialize_part(part, &workspace, &attachment_dir).await? {
            Some(part) => parts.push(part),
            None => {}
        }
    }
    OneOrMany::many(parts).map_err(|_| anyhow::anyhow!("input must contain visible content"))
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
            UserContent::Text(Text { text: value }) => {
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
    push_count(&mut extras, images, "image");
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

pub fn message_user_content_summary(message: &rig_core::message::Message) -> String {
    match message {
        rig_core::message::Message::User { content } => summarize_user_content(content),
        rig_core::message::Message::System { content } => content.clone(),
        rig_core::message::Message::Assistant { content, .. } => content
            .iter()
            .filter_map(|part| match part {
                rig_core::message::AssistantContent::Text(Text { text }) => Some(text.clone()),
                rig_core::message::AssistantContent::Reasoning(reasoning) => {
                    Some(reasoning.display_text())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

async fn materialize_part(
    part: UserContent,
    workspace: &Path,
    attachment_dir: &Path,
) -> Result<Option<UserContent>> {
    match part {
        UserContent::Text(Text { text }) => {
            let text = text.trim().to_string();
            Ok((!text.is_empty()).then(|| UserContent::text(text)))
        }
        UserContent::ToolResult(result) => Ok(Some(UserContent::ToolResult(result))),
        UserContent::Image(image) => Ok(Some(UserContent::Image(
            materialize_image(image, workspace, attachment_dir).await?,
        ))),
        UserContent::Audio(audio) => Ok(Some(UserContent::Audio(
            materialize_audio(audio, workspace, attachment_dir).await?,
        ))),
        UserContent::Video(video) => Ok(Some(UserContent::Video(
            materialize_video(video, workspace, attachment_dir).await?,
        ))),
        UserContent::Document(document) => {
            materialize_document(document, workspace, attachment_dir).await
        }
    }
}

async fn materialize_image(
    mut image: Image,
    workspace: &Path,
    attachment_dir: &Path,
) -> Result<Image> {
    let media_type = image
        .media_type
        .clone()
        .or_else(|| Some(ImageMediaType::PNG));
    image.data = materialize_media_source(
        image.data,
        workspace,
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

async fn materialize_audio(
    mut audio: Audio,
    workspace: &Path,
    attachment_dir: &Path,
) -> Result<Audio> {
    let media_type = audio
        .media_type
        .clone()
        .or_else(|| Some(AudioMediaType::WAV));
    audio.data = materialize_media_source(
        audio.data,
        workspace,
        attachment_dir,
        media_type.as_ref().map(MimeType::to_mime_type),
        "audio",
    )
    .await?;
    audio.media_type = media_type;
    Ok(audio)
}

async fn materialize_video(
    mut video: Video,
    workspace: &Path,
    attachment_dir: &Path,
) -> Result<Video> {
    let media_type = video
        .media_type
        .clone()
        .or_else(|| Some(VideoMediaType::MP4));
    video.data = materialize_media_source(
        video.data,
        workspace,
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
    workspace: &Path,
    attachment_dir: &Path,
) -> Result<Option<UserContent>> {
    let mime = document
        .media_type
        .as_ref()
        .map(MimeType::to_mime_type)
        .unwrap_or("application/octet-stream");
    match materialize_document_source(document.data, workspace, attachment_dir, mime).await? {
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
    workspace: &Path,
    attachment_dir: &Path,
    mime: &str,
) -> Result<DocumentMaterialization> {
    match source {
        DocumentSourceKind::Url(url) if is_file_url(&url) => {
            let source = file_url_to_path(&url)?;
            let materialized = copy_local_file(&source, workspace, attachment_dir, None).await?;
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
    workspace: &Path,
    attachment_dir: &Path,
    mime: Option<&str>,
    prefix: &str,
) -> Result<DocumentSourceKind> {
    match source {
        DocumentSourceKind::Url(url) if is_file_url(&url) => {
            let source = file_url_to_path(&url)?;
            let materialized = copy_local_file(&source, workspace, attachment_dir, None).await?;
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
    workspace: &Path,
    attachment_dir: &Path,
    preferred_name: Option<&str>,
) -> Result<MaterializedFile> {
    let original = source
        .canonicalize()
        .with_context(|| format!("failed to resolve input file {}", source.display()))?;
    if !original.starts_with(workspace) {
        bail!(
            "input attachment must be inside workspace: {}",
            original.display()
        );
    }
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
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let file = workspace.join("note.txt");
        tokio::fs::write(&file, "hello").await.unwrap();

        let input = OneOrMany::one(UserContent::document_url(
            file_path_to_url(&file),
            Some(DocumentMediaType::TXT),
        ));
        let materialized = materialize_user_content(input, &workspace, &private, "run")
            .await
            .unwrap();
        assert!(matches!(
            materialized.first_ref(),
            UserContent::Text(Text { text }) if text.contains("hello")
        ));
    }

    #[tokio::test]
    async fn rejects_attachment_outside_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        let private = tmp.path().join("private");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let file = tmp.path().join("outside.png");
        tokio::fs::write(&file, "hello").await.unwrap();
        let input = OneOrMany::one(UserContent::image_url(
            file_path_to_url(&file),
            Some(ImageMediaType::PNG),
            Some(ImageDetail::Auto),
        ));
        let err = materialize_user_content(input, &workspace, &private, "run")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("inside workspace"));
    }

    #[tokio::test]
    async fn binary_file_becomes_reference() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        let private = tmp.path().join("private");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let file = workspace.join("blob.bin");
        tokio::fs::write(&file, [0xff, 0x00, 0x01]).await.unwrap();
        let input = OneOrMany::one(UserContent::document_url(file_path_to_url(&file), None));
        let materialized = materialize_user_content(input, &workspace, &private, "run")
            .await
            .unwrap();
        assert!(matches!(
            materialized.first_ref(),
            UserContent::Text(Text { text }) if text.contains("blob.bin")
        ));
    }

    #[tokio::test]
    async fn url_media_keeps_url_reference() {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = tmp.path().join("workspace");
        let private = tmp.path().join("private");
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let input = OneOrMany::one(UserContent::audio_url(
            "https://example.com/a.wav",
            Some(AudioMediaType::WAV),
        ));
        let materialized = materialize_user_content(input, &workspace, &private, "run")
            .await
            .unwrap();
        assert!(matches!(
            materialized.first_ref(),
            UserContent::Audio(Audio { data: DocumentSourceKind::Url(url), .. }) if url == "https://example.com/a.wav"
        ));
    }
}
