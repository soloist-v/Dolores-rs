use crate::database::crud::open_sqlite_pool;

use crate::database::model::{ConversationData, Table};
use crate::storage::{ConversationStore, PrivateDir};
use crate::utils::AsPosixPath;
use anyhow::{bail, Result};
use base64::Engine;
use rig_core::message::{
    AssistantContent, Audio, DocumentSourceKind, Image, Message, MimeType, Text, UserContent, Video,
};
use rig_core::OneOrMany;
use serde::Serialize;
use serde_json::Value;
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;

#[derive(Debug, Clone)]
pub(crate) struct SessionStore {
    root: PathBuf,
    session_id: String,
    conversation_db: PathBuf,
    private_dir: PrivateDir,
    processes_dir: PathBuf,
    conversation_dir: PathBuf,
    subsessions_dir: PathBuf,
    pool: SqlitePool,
}

impl SessionStore {
    pub(crate) async fn create(id: String, root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref();
        tokio::fs::create_dir_all(root).await?;
        let private_dir = root.join("private");
        tokio::fs::create_dir_all(&private_dir).await?;
        let processes_dir = root.join("processes");
        tokio::fs::create_dir_all(&processes_dir).await?;
        let conversation_dir = root.join("conversation");
        tokio::fs::create_dir_all(&conversation_dir).await?;
        let subsessions_dir = root.join("subsessions");
        tokio::fs::create_dir_all(&conversation_dir).await?;
        let conversation_db = root.join("conversation.db");
        let pool = open_sqlite_pool(&conversation_db).await?;
        ConversationData::create_schema(&pool).await?;
        Ok(Self {
            root: root.to_path_buf(),
            session_id: id,
            conversation_db,
            private_dir: PrivateDir::new(private_dir),
            processes_dir,
            conversation_dir,
            subsessions_dir,
            pool,
        })
    }
    pub(crate) fn session_id(&self) -> &str {
        &self.session_id
    }
    pub(crate) fn create_conversation_store(&self) -> ConversationStore {
        ConversationStore::new(self.pool.clone())
    }

    pub(crate) fn root(&self) -> &Path {
        self.root.as_path()
    }

    pub(crate) fn private_dir(&self) -> &PrivateDir {
        &self.private_dir
    }

    pub(crate) fn processes_dir(&self) -> &Path {
        self.processes_dir.as_path()
    }

    pub(crate) fn conversation_dir(&self) -> &Path {
        self.conversation_dir.as_path()
    }

    /// Returns a clone of the underlying conversation `SqlitePool` so other
    /// components (e.g. `AgentLogger`) can talk to the `messages` table
    /// directly without going through the rest of `SessionStore`'s state.
    pub(crate) fn conversation_pool(&self) -> SqlitePool {
        self.pool.clone()
    }

    pub(crate) fn subsessions_dir(&self) -> &Path {
        self.subsessions_dir.as_path()
    }

    pub(crate) async fn create_subsession(&self) -> Result<Self> {
        create_session(self.subsessions_dir.as_path()).await
    }
}

pub async fn create_session(sessions_dir: impl AsRef<Path>) -> Result<SessionStore> {
    let id = uuid::Uuid::now_v7();
    let id = id.to_string();
    let session_dir = sessions_dir.as_ref().join(id.as_str());
    tokio::fs::create_dir_all(&session_dir).await?;
    let sess = SessionStore::create(id, &session_dir).await?;
    Ok(sess)
}

async fn archive_user_content_for_conversation(
    content: OneOrMany<UserContent>,
    session_root: &Path,
    seq: u64,
) -> Result<OneOrMany<UserContent>> {
    let mut archived = Vec::new();
    for item in content {
        archived.push(match item {
            UserContent::Image(image) => {
                UserContent::Image(archive_image_for_conversation(image, session_root, seq).await?)
            }
            UserContent::Audio(audio) => {
                UserContent::Audio(archive_audio_for_conversation(audio, session_root, seq).await?)
            }
            UserContent::Video(video) => {
                UserContent::Video(archive_video_for_conversation(video, session_root, seq).await?)
            }
            other => other,
        });
    }
    OneOrMany::many(archived).map_err(|_| anyhow::anyhow!("message content must not be empty"))
}

async fn archive_assistant_content_for_conversation(
    content: OneOrMany<AssistantContent>,
    session_root: &Path,
    seq: u64,
) -> Result<OneOrMany<AssistantContent>> {
    let mut archived = Vec::new();
    for item in content {
        archived.push(match item {
            AssistantContent::Image(image) => AssistantContent::Image(
                archive_image_for_conversation(image, session_root, seq).await?,
            ),
            other => other,
        });
    }
    OneOrMany::many(archived).map_err(|_| anyhow::anyhow!("message content must not be empty"))
}

async fn archive_image_for_conversation(
    mut image: Image,
    session_root: &Path,
    seq: u64,
) -> Result<Image> {
    let mime = image
        .media_type
        .as_ref()
        .map(MimeType::to_mime_type)
        .unwrap_or("image/png");
    image.data = archive_media_source_for_conversation(
        image.data,
        session_root,
        seq,
        "images",
        extension_for_mime(mime).unwrap_or("png"),
    )
    .await?;
    Ok(image)
}

async fn archive_audio_for_conversation(
    mut audio: Audio,
    session_root: &Path,
    seq: u64,
) -> Result<Audio> {
    let mime = audio
        .media_type
        .as_ref()
        .map(MimeType::to_mime_type)
        .unwrap_or("audio/wav");
    audio.data = archive_media_source_for_conversation(
        audio.data,
        session_root,
        seq,
        "audio",
        extension_for_mime(mime).unwrap_or("bin"),
    )
    .await?;
    Ok(audio)
}

async fn archive_video_for_conversation(
    mut video: Video,
    session_root: &Path,
    seq: u64,
) -> Result<Video> {
    let mime = video
        .media_type
        .as_ref()
        .map(MimeType::to_mime_type)
        .unwrap_or("video/mp4");
    video.data = archive_media_source_for_conversation(
        video.data,
        session_root,
        seq,
        "video",
        extension_for_mime(mime).unwrap_or("bin"),
    )
    .await?;
    Ok(video)
}

async fn archive_media_source_for_conversation(
    source: DocumentSourceKind,
    session_root: &Path,
    seq: u64,
    kind: &str,
    extension: &str,
) -> Result<DocumentSourceKind> {
    let bytes = match source {
        DocumentSourceKind::Base64(data) => decode_base64_media(&data)?,
        DocumentSourceKind::Raw(bytes) => bytes,
        other => return Ok(other),
    };
    let dir = session_root
        .join("conversation-media")
        .join(format!("{seq:08}"));
    tokio::fs::create_dir_all(&dir).await?;
    let path = dir.join(format!(
        "{}-{}.{}",
        kind,
        uuid::Uuid::new_v4().simple(),
        extension.trim_start_matches('.')
    ));
    tokio::fs::write(&path, bytes).await?;
    Ok(DocumentSourceKind::Url(format!(
        "file://{}",
        path.as_posix_path()
    )))
}

fn decode_base64_media(data: &str) -> Result<Vec<u8>> {
    let data = data
        .split_once(',')
        .map(|(_, value)| value)
        .unwrap_or(data)
        .trim();
    Ok(base64::engine::general_purpose::STANDARD.decode(data)?)
}

fn extension_for_mime(mime_type: &str) -> Option<&'static str> {
    Some(match mime_type {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "audio/wav" => "wav",
        "audio/mp3" | "audio/mpeg" => "mp3",
        "audio/aac" => "aac",
        "audio/ogg" => "ogg",
        "audio/flac" => "flac",
        "audio/m4a" => "m4a",
        "video/mp4" => "mp4",
        "video/mov" | "video/quicktime" => "mov",
        "video/webm" => "webm",
        "video/avi" => "avi",
        _ => return None,
    })
}

fn user_message_text(message: &Message) -> String {
    let Message::User { content } = message else {
        return String::new();
    };
    content
        .iter()
        .filter_map(|part| match part {
            UserContent::Text(Text { text, .. }) => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

async fn next_conversation_seq(path: &Path) -> Result<u64> {
    let text = match tokio::fs::read_to_string(path).await {
        Ok(text) => text,
        Err(exc) if exc.kind() == std::io::ErrorKind::NotFound => return Ok(1),
        Err(exc) => return Err(exc.into()),
    };
    let mut max_seq = 0;
    for line in text.lines() {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(seq) = value.get("seq").and_then(Value::as_u64) {
            max_seq = max_seq.max(seq);
        }
    }
    Ok(max_seq + 1)
}

fn session_id_from_root(root: &Path) -> String {
    root.file_name()
        .map(|value| value.to_string_lossy().to_string())
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "session".to_string())
}

async fn append_jsonl<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .await?;
    let mut line = serde_json::to_string(value)?;
    line.push('\n');
    file.write_all(line.as_bytes()).await?;
    file.flush().await?;
    Ok(())
}

fn resolve_session_file(root: &Path, requested: &str) -> Result<PathBuf> {
    let requested = Path::new(requested.trim());
    if requested.is_absolute() {
        bail!("session store paths must be relative");
    }
    let normalized = requested.as_posix_path();
    if normalized.is_empty() || normalized.contains("..") || normalized.contains("./") {
        bail!("session store path must not traverse directories");
    }
    Ok(root.join(requested))
}
