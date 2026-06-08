use crate::context::AgentContext;
use crate::database::crud::{common::open_sqlite_pool, session_store as session_store_crud};
use crate::database::model::{AppendConversationResult, ConversationRecord};
use crate::utils::AsPosixPath;
use anyhow::{Result, bail};
use base64::Engine;
use chrono::Utc;
use rig_core::OneOrMany;
use rig_core::message::{
    AssistantContent, Audio, DocumentSourceKind, Image, Message, MimeType, Text, UserContent, Video,
};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;

const CONVERSATION_FILE: &str = "conversation.jsonl";

#[derive(Debug)]
struct SessionStoreInner {
    root: PathBuf,
    next_seq: u64,
    session_id: String,
    pool: SqlitePool,
}

#[derive(Debug, Clone)]
pub struct SessionStore {
    inner: Arc<Mutex<SessionStoreInner>>,
}

impl SessionStore {
    pub async fn create(root: PathBuf) -> Result<Self> {
        tokio::fs::create_dir_all(&root).await?;
        let next_seq = next_conversation_seq(&root.join(CONVERSATION_FILE)).await?;
        let session_id = session_id_from_root(&root);
        let pool = open_sqlite_pool(&root.join("session.sqlite")).await?;
        session_store_crud::create_schema(&pool).await?;
        Ok(Self {
            inner: Arc::new(Mutex::new(SessionStoreInner {
                root,
                next_seq,
                session_id,
                pool,
            })),
        })
    }

    pub async fn append_message(&self, message: &Message) -> Result<AppendConversationResult> {
        self.append_message_with_metadata(message, &json!({})).await
    }

    pub async fn append_message_with_metadata(
        &self,
        message: &Message,
        metadata: &Value,
    ) -> Result<AppendConversationResult> {
        let mut inner = self.inner.lock().await;
        let seq = inner.next_seq;
        inner.next_seq += 1;
        let conversation_message =
            archive_message_for_conversation(message.clone(), &inner.root, seq).await?;
        let record = ConversationRecord {
            seq,
            ts: Utc::now(),
            message: conversation_message,
        };
        let conversation_path = inner.root.join(CONVERSATION_FILE);
        append_jsonl(&conversation_path, &record).await?;
        let history_message_id = session_store_crud::insert_history_message(
            &inner.pool,
            &inner.session_id,
            seq,
            record.ts,
            message,
            metadata,
        )
        .await?;
        Ok(AppendConversationResult {
            seq,
            history_message_id,
            conversation_path,
        })
    }

    pub async fn save_context(&self, context: &AgentContext) -> Result<()> {
        let updated_at = Utc::now();
        let (session_id, pool) = {
            let inner = self.inner.lock().await;
            (inner.session_id.clone(), inner.pool.clone())
        };
        let history_message_id =
            session_store_crud::latest_history_message_id(&pool, &session_id).await?;
        let mut agent_context = context.snapshot();
        agent_context
            .as_object_mut()
            .and_then(|obj| obj.remove("history"));
        if !agent_context.is_object() {
            bail!("AgentContext snapshot must be a JSON object");
        }
        let message_count =
            context.history().len().saturating_sub(1) + usize::from(context.prompt().is_some());

        let state = json!({
            "schema_version": 1,
            "updated_at": updated_at,
            "history_ref": {
                "message_count": message_count,
                "conversation_path": CONVERSATION_FILE,
                "history_message_id": history_message_id,
            },
            "agent_context": agent_context,
        });
        session_store_crud::insert_state_snapshot(
            &pool,
            &session_id,
            history_message_id,
            updated_at,
            &state,
        )
        .await?;
        Ok(())
    }

    pub async fn load_context(&self) -> Result<Option<AgentContext>> {
        let Some((mut agent_context, history_message_id)) =
            self.latest_agent_context_state().await?
        else {
            return Ok(None);
        };
        let history = self.history_messages_until(history_message_id).await?;
        agent_context["history"] = history;
        Ok(Some(AgentContext::from_snapshot(&agent_context)?))
    }

    pub async fn read_conversation_file(&self) -> Result<Option<String>> {
        self.read_file_if_exists(CONVERSATION_FILE).await
    }

    pub async fn conversation_path(&self) -> PathBuf {
        self.inner.lock().await.root.join(CONVERSATION_FILE)
    }

    pub async fn reset_from_user_message_index(
        &self,
        user_message_index: i64,
    ) -> Result<Option<String>> {
        let (session_id, pool) = {
            let inner = self.inner.lock().await;
            (inner.session_id.clone(), inner.pool.clone())
        };
        let Some(message) = session_store_crud::reset_from_user_message_index(
            &pool,
            &session_id,
            user_message_index,
        )
        .await?
        else {
            return Ok(None);
        };
        Ok(Some(user_message_text(&message)))
    }

    pub async fn root(&self) -> PathBuf {
        self.inner.lock().await.root.clone()
    }

    pub async fn last_conversation_seq(&self) -> u64 {
        self.inner.lock().await.next_seq.saturating_sub(1)
    }

    async fn latest_agent_context_state(&self) -> Result<Option<(Value, Option<i64>)>> {
        let (session_id, pool) = {
            let inner = self.inner.lock().await;
            (inner.session_id.clone(), inner.pool.clone())
        };
        let Some(snapshot) = session_store_crud::latest_state_snapshot(&pool, &session_id).await?
        else {
            return Ok(None);
        };
        let agent_context = snapshot
            .state
            .get("agent_context")
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("state snapshot is missing agent_context"))?;
        if !agent_context.is_object() {
            bail!("state snapshot agent_context must be an object");
        }
        Ok(Some((agent_context, snapshot.history_message_id)))
    }

    async fn history_messages_until(&self, history_message_id: Option<i64>) -> Result<Value> {
        let (session_id, pool) = {
            let inner = self.inner.lock().await;
            (inner.session_id.clone(), inner.pool.clone())
        };
        let history =
            session_store_crud::history_messages_until(&pool, &session_id, history_message_id)
                .await?;
        let history = history
            .into_iter()
            .map(|record| serde_json::to_value(record.message))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(Value::Array(history))
    }

    async fn read_file_if_exists(&self, path: &str) -> Result<Option<String>> {
        let root = self.root().await;
        let path = resolve_session_file(&root, path)?;
        match tokio::fs::read_to_string(path).await {
            Ok(text) => Ok(Some(text)),
            Err(exc) if exc.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(exc) => Err(exc.into()),
        }
    }
}

async fn archive_message_for_conversation(
    message: Message,
    session_root: &Path,
    seq: u64,
) -> Result<Message> {
    match message {
        Message::User { content } => Ok(Message::User {
            content: archive_user_content_for_conversation(content, session_root, seq).await?,
        }),
        Message::Assistant { id, content } => Ok(Message::Assistant {
            id,
            content: archive_assistant_content_for_conversation(content, session_root, seq).await?,
        }),
        other => Ok(other),
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::message_text;
    use sqlx::Row;

    #[tokio::test]
    async fn appends_conversation_jsonl_with_sequence_numbers() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SessionStore::create(tmp.path().join("session"))
            .await
            .unwrap();
        let first = Message::user("hello");
        let second = Message::assistant("hi");
        let first_result = store.append_message(&first).await.unwrap();
        let second_result = store.append_message(&second).await.unwrap();
        assert_eq!(first_result.seq, 1);
        assert_eq!(second_result.seq, 2);
        assert!(first_result.history_message_id > 0);
        assert!(second_result.history_message_id > first_result.history_message_id);
        assert!(
            first_result
                .conversation_path
                .ends_with("conversation.jsonl")
        );

        let text = store.read_conversation_file().await.unwrap().unwrap();
        let seqs = text
            .lines()
            .map(|line| {
                serde_json::from_str::<Value>(line).unwrap()["seq"]
                    .as_u64()
                    .unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(seqs, vec![1, 2]);

        let pool = store.inner.lock().await.pool.clone();
        let rows = sqlx::query(
            "SELECT conversation_seq, role, message_json FROM history_messages ORDER BY id ASC",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].get::<i64, _>("conversation_seq"), 1);
        assert_eq!(rows[0].get::<String, _>("role"), "user");
        let stored_first: Message =
            serde_json::from_str(&rows[0].get::<String, _>("message_json")).unwrap();
        assert_eq!(
            serde_json::to_value(stored_first).unwrap(),
            serde_json::to_value(first).unwrap()
        );
    }

    #[tokio::test]
    async fn conversation_jsonl_archives_base64_media_as_file_url_without_changing_history() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SessionStore::create(tmp.path().join("session"))
            .await
            .unwrap();
        let message = Message::User {
            content: OneOrMany::one(UserContent::Image(Image {
                data: DocumentSourceKind::Base64("aGVsbG8=".into()),
                media_type: Some(rig_core::message::ImageMediaType::PNG),
                detail: None,
                additional_params: None,
            })),
        };

        store.append_message(&message).await.unwrap();

        let text = store.read_conversation_file().await.unwrap().unwrap();
        assert!(!text.contains("aGVsbG8="));
        let record: ConversationRecord =
            serde_json::from_str(text.lines().next().unwrap()).unwrap();
        let Message::User { content } = record.message else {
            panic!("expected archived user message");
        };
        let UserContent::Image(image) = content.first_ref() else {
            panic!("expected archived image");
        };
        let DocumentSourceKind::Url(url) = &image.data else {
            panic!("expected archived file URL");
        };
        assert!(url.starts_with("file://"));
        let path = PathBuf::from(url.strip_prefix("file://").unwrap());
        assert_eq!(tokio::fs::read(path).await.unwrap(), b"hello");

        let pool = store.inner.lock().await.pool.clone();
        let row = sqlx::query("SELECT message_json FROM history_messages ORDER BY id ASC LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
        let stored: Message = serde_json::from_str(&row.get::<String, _>("message_json")).unwrap();
        assert_eq!(
            serde_json::to_value(stored).unwrap(),
            serde_json::to_value(message).unwrap()
        );
    }

    #[tokio::test]
    async fn saves_state_and_history_then_restores_context() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SessionStore::create(tmp.path().join("session"))
            .await
            .unwrap();
        let mut ctx = AgentContext::new("sys", "id", vec!["rule".into()]);
        ctx.add_user_message(Message::user("hello")).unwrap();
        store.append_message(&Message::user("hello")).await.unwrap();

        store.save_context(&ctx).await.unwrap();
        let pool = store.inner.lock().await.pool.clone();
        let snapshot_count: i64 = sqlx::query("SELECT COUNT(*) AS c FROM state_snapshots")
            .fetch_one(&pool)
            .await
            .unwrap()
            .get("c");
        assert_eq!(snapshot_count, 1);

        let restored = store.load_context().await.unwrap().unwrap();
        assert_eq!(restored.history().len(), 1);
        assert_eq!(message_text(restored.prompt().unwrap()), "hello");
    }

    #[tokio::test]
    async fn reset_from_user_message_index_deletes_history_and_later_state() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SessionStore::create(tmp.path().join("session"))
            .await
            .unwrap();
        let mut ctx = AgentContext::new("sys", "id", Vec::new());
        ctx.add_user_message(Message::user("first")).unwrap();
        store.append_message(&Message::user("first")).await.unwrap();
        ctx.push_message(Message::assistant("answer one"));
        store
            .append_message(&Message::assistant("answer one"))
            .await
            .unwrap();
        store.save_context(&ctx).await.unwrap();

        ctx.add_user_message(Message::user("second")).unwrap();
        store
            .append_message(&Message::user("second"))
            .await
            .unwrap();
        ctx.push_message(Message::assistant("answer two"));
        store
            .append_message(&Message::assistant("answer two"))
            .await
            .unwrap();
        store.save_context(&ctx).await.unwrap();

        let text = store
            .reset_from_user_message_index(2)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(text, "second");
        let pool = store.inner.lock().await.pool.clone();
        let history_count: i64 = sqlx::query("SELECT COUNT(*) AS c FROM history_messages")
            .fetch_one(&pool)
            .await
            .unwrap()
            .get("c");
        assert_eq!(history_count, 2);
        let snapshot_count: i64 = sqlx::query("SELECT COUNT(*) AS c FROM state_snapshots")
            .fetch_one(&pool)
            .await
            .unwrap()
            .get("c");
        assert_eq!(snapshot_count, 1);

        let restored = store.load_context().await.unwrap().unwrap();
        assert_eq!(restored.history().len(), 2);
        assert_eq!(message_text(restored.prompt().unwrap()), "answer one");
    }

    #[tokio::test]
    async fn reset_from_user_message_index_ignores_synthetic_user_messages() {
        let tmp = tempfile::tempdir().unwrap();
        let store = SessionStore::create(tmp.path().join("session"))
            .await
            .unwrap();

        store.append_message(&Message::user("first")).await.unwrap();
        store
            .append_message(&Message::assistant("answer one"))
            .await
            .unwrap();
        store
            .append_message_with_metadata(
                &Message::user("synthetic screen"),
                &json!({
                    "synthetic": true,
                    "source": "tool",
                }),
            )
            .await
            .unwrap();
        store
            .append_message(&Message::assistant("after synthetic"))
            .await
            .unwrap();
        store
            .append_message(&Message::user("second"))
            .await
            .unwrap();
        store
            .append_message(&Message::assistant("answer two"))
            .await
            .unwrap();

        let text = store
            .reset_from_user_message_index(2)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(text, "second");

        let pool = store.inner.lock().await.pool.clone();
        let rows = sqlx::query("SELECT role, message_json FROM history_messages ORDER BY id ASC")
            .fetch_all(&pool)
            .await
            .unwrap();
        let texts = rows
            .into_iter()
            .map(|row| {
                let message: Message =
                    serde_json::from_str(&row.get::<String, _>("message_json")).unwrap();
                user_message_text(&message)
            })
            .collect::<Vec<_>>();
        assert_eq!(texts, vec!["first", "", "synthetic screen", ""]);
    }
}
