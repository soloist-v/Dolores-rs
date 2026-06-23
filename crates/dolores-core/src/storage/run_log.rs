use super::{SessionMetadata, SessionStatus};
use crate::database::crud::common::open_sqlite_pool;
use crate::database::crud::run_log as run_log_crud;
use crate::database::model::{
    ChatItemRecord, ChatTimelinePage, SessionSummary, StreamChunkRecord, ToolCallRecord,
};
use crate::input::user_content_text_from_value;
use anyhow::Result;
use serde_json::Value;
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

#[derive(Debug, Clone)]
pub struct RunLogNotification {
    pub session_id: String,
    pub event_type: String,
    pub entity_kind: Option<String>,
    pub entity_id: Option<String>,
}

pub type RunLogNotifier = Arc<dyn Fn(RunLogNotification) + Send + Sync>;

#[derive(Debug)]
enum Op {
    StartSession {
        session_id: String,
        initial_user_text: String,
        private_dir_id: String,
        root_generation_id: i64,
    },
    EndSession {
        session_id: String,
        status: SessionStatus,
    },
    Event {
        session_id: String,
        run_id: String,
        phase: String,
        generation_id: i64,
        reboot_depth: i64,
        event_type: String,
        turn: Option<i64>,
        payload: Value,
    },
    StreamChunk(StreamChunkEvent),
    UpdateToolCallMetadata {
        session_id: String,
        tool_call_id: String,
        tool_name: String,
        metadata: Value,
        reply: oneshot::Sender<Result<()>>,
    },
    ResetFromUserChatItem {
        session_id: String,
        item_id: i64,
        reply: oneshot::Sender<Result<Option<ResetFromChatItemResult>>>,
    },
    Flush(oneshot::Sender<()>),
}

#[derive(Clone, Debug)]
pub struct RunLog {
    pool: SqlitePool,
    sender: mpsc::UnboundedSender<Op>,
}

#[derive(Debug, Clone)]
pub struct EventRecord {
    pub session_id: String,
    pub run_id: String,
    pub event_type: String,
    pub turn: Option<i64>,
    pub generation_id: i64,
    pub reboot_depth: i64,
    pub phase: String,
    pub payload: Value,
}

#[derive(Debug, Clone)]
pub struct StreamChunkEvent {
    pub session_id: String,
    pub run_id: String,
    pub kind: String,
    pub content: String,
    pub turn: Option<i64>,
    pub generation_id: i64,
    pub reboot_depth: i64,
    pub phase: String,
}

#[derive(Debug, Clone)]
pub struct ResetFromChatItemResult {
    pub input_text: String,
    pub user_message_index: i64,
    pub previous_preview: String,
}

impl RunLog {
    pub async fn init(sqlite_path: &std::path::Path) -> Result<Self> {
        Self::init_with_notifier(sqlite_path, None).await
    }

    pub async fn init_with_notifier(
        sqlite_path: &std::path::Path,
        notifier: Option<RunLogNotifier>,
    ) -> Result<Self> {
        let pool = open_sqlite_pool(sqlite_path).await?;
        run_log_crud::create_schema(&pool).await?;
        let (sender, receiver) = mpsc::unbounded_channel();
        tokio::spawn(writer_loop(pool.clone(), receiver, notifier));
        Ok(Self { pool, sender })
    }

    pub fn start_session(
        &self,
        session_id: impl Into<String>,
        initial_user_text: impl Into<String>,
        private_dir_id: impl Into<String>,
        root_generation_id: i64,
    ) {
        let _ = self.sender.send(Op::StartSession {
            session_id: session_id.into(),
            initial_user_text: initial_user_text.into(),
            private_dir_id: private_dir_id.into(),
            root_generation_id,
        });
    }

    pub fn end_session(&self, session_id: &str, status: SessionStatus) {
        let _ = self.sender.send(Op::EndSession {
            session_id: session_id.to_string(),
            status,
        });
    }

    pub fn event(&self, record: EventRecord) {
        let _ = self.sender.send(Op::Event {
            session_id: record.session_id,
            run_id: record.run_id,
            phase: record.phase,
            generation_id: record.generation_id,
            reboot_depth: record.reboot_depth,
            event_type: record.event_type,
            turn: record.turn,
            payload: record.payload,
        });
    }

    pub fn stream_chunk(&self, event: StreamChunkEvent) {
        if event.content.is_empty() {
            return;
        }
        let _ = self.sender.send(Op::StreamChunk(event));
    }

    pub async fn flush(&self) {
        let (tx, rx) = oneshot::channel();
        let _ = self.sender.send(Op::Flush(tx));
        let _ = rx.await;
    }

    pub async fn update_tool_call_metadata(
        &self,
        session_id: impl Into<String>,
        tool_call_id: impl Into<String>,
        tool_name: impl Into<String>,
        metadata: Value,
    ) -> Result<()> {
        let (reply, rx) = oneshot::channel();
        let _ = self.sender.send(Op::UpdateToolCallMetadata {
            session_id: session_id.into(),
            tool_call_id: tool_call_id.into(),
            tool_name: tool_name.into(),
            metadata,
            reply,
        });
        rx.await
            .unwrap_or_else(|_| Err(anyhow::anyhow!("run log writer is closed")))
    }

    pub async fn ping(&self) -> Result<()> {
        run_log_crud::ping(&self.pool).await
    }

    pub async fn list_sessions(&self) -> Result<Vec<SessionSummary>> {
        run_log_crud::list_sessions(&self.pool).await
    }

    pub async fn get_session(&self, session_id: &str) -> Result<Option<SessionSummary>> {
        run_log_crud::get_session(&self.pool, session_id).await
    }

    pub async fn upsert_session_metadata(&self, metadata: SessionMetadata) -> Result<()> {
        run_log_crud::upsert_session_metadata(&self.pool, metadata).await
    }

    pub async fn load_chat_timeline(
        &self,
        session_id: &str,
        after_seq: Option<i64>,
        limit: i64,
    ) -> Result<Vec<ChatItemRecord>> {
        run_log_crud::load_chat_timeline(&self.pool, session_id, after_seq, limit).await
    }

    pub async fn load_chat_timeline_before(
        &self,
        session_id: &str,
        before_seq: i64,
        limit: i64,
    ) -> Result<Vec<ChatItemRecord>> {
        run_log_crud::load_chat_timeline_before(&self.pool, session_id, before_seq, limit).await
    }

    pub async fn load_chat_timeline_page(
        &self,
        session_id: &str,
        page: i64,
        page_size: i64,
    ) -> Result<ChatTimelinePage> {
        run_log_crud::load_chat_timeline_page(&self.pool, session_id, page, page_size).await
    }

    pub async fn load_tool_call(&self, tool_call_id: i64) -> Result<Option<ToolCallRecord>> {
        run_log_crud::load_tool_call(&self.pool, tool_call_id).await
    }

    pub async fn load_stream_chunks(
        &self,
        item_id: i64,
        after_chunk_seq: Option<i64>,
    ) -> Result<Vec<StreamChunkRecord>> {
        run_log_crud::load_stream_chunks(&self.pool, item_id, after_chunk_seq).await
    }

    pub async fn reset_from_user_chat_item(
        &self,
        session_id: &str,
        item_id: i64,
    ) -> Result<Option<ResetFromChatItemResult>> {
        let (reply, rx) = oneshot::channel();
        let _ = self.sender.send(Op::ResetFromUserChatItem {
            session_id: session_id.to_string(),
            item_id,
            reply,
        });
        rx.await?
    }
}

async fn writer_loop(
    pool: SqlitePool,
    mut receiver: mpsc::UnboundedReceiver<Op>,
    notifier: Option<RunLogNotifier>,
) {
    let mut event_seqs: HashMap<String, i64> = HashMap::new();
    let mut item_seqs: HashMap<String, i64> = HashMap::new();
    let mut stream_items: HashMap<StreamItemKey, i64> = HashMap::new();
    while let Some(op) = receiver.recv().await {
        match op {
            Op::StartSession {
                session_id,
                initial_user_text,
                private_dir_id,
                root_generation_id,
            } => {
                event_seqs.remove(&session_id);
                item_seqs.remove(&session_id);
                stream_items.retain(|key, _| key.session_id != session_id);
                run_log_crud::start_session(
                    &pool,
                    &session_id,
                    &initial_user_text,
                    &private_dir_id,
                    root_generation_id,
                )
                .await;
                notify_run_log(
                    &notifier,
                    RunLogNotification {
                        session_id,
                        event_type: "start_session".into(),
                        entity_kind: Some("session".into()),
                        entity_id: None,
                    },
                );
            }
            Op::EndSession { session_id, status } => {
                stream_items.retain(|key, _| key.session_id != session_id);
                run_log_crud::end_session(&pool, &session_id, status).await;
                notify_run_log(
                    &notifier,
                    RunLogNotification {
                        session_id,
                        event_type: "end_session".into(),
                        entity_kind: Some("session".into()),
                        entity_id: None,
                    },
                );
            }
            Op::Event {
                session_id,
                run_id,
                phase,
                generation_id,
                reboot_depth,
                event_type,
                turn,
                payload,
            } => {
                let Some(event_id) = run_log_crud::insert_event(
                    &pool,
                    &mut event_seqs,
                    run_log_crud::NewEvent {
                        session_id: &session_id,
                        run_id: &run_id,
                        phase: &phase,
                        generation_id,
                        reboot_depth,
                        event_type: &event_type,
                        turn,
                        payload: &payload,
                    },
                )
                .await
                else {
                    continue;
                };
                let notify = RunLogNotification {
                    session_id: session_id.clone(),
                    event_type: event_type.clone(),
                    entity_kind: entity_kind_for_event(&event_type).map(ToString::to_string),
                    entity_id: entity_id_for_event(&event_type, &payload),
                };
                mirror_event_to_read_model(
                    &pool,
                    &mut item_seqs,
                    &mut stream_items,
                    MirrorEvent {
                        source_event_id: event_id,
                        session_id,
                        run_id,
                        phase,
                        generation_id,
                        reboot_depth,
                        event_type,
                        turn,
                        payload,
                    },
                )
                .await;
                notify_run_log(&notifier, notify);
            }
            Op::StreamChunk(event) => {
                let notification = RunLogNotification {
                    session_id: event.session_id.clone(),
                    event_type: format!("{}_delta", event.kind),
                    entity_kind: Some(event.kind.clone()),
                    entity_id: None,
                };
                let result = append_stream_chunk(
                    &pool,
                    &mut event_seqs,
                    &mut item_seqs,
                    &mut stream_items,
                    event,
                )
                .await;
                if result.is_ok() {
                    notify_run_log(&notifier, notification);
                }
            }
            Op::UpdateToolCallMetadata {
                session_id,
                tool_call_id,
                tool_name,
                metadata,
                reply,
            } => {
                let result = run_log_crud::update_tool_call_metadata(
                    &pool,
                    &session_id,
                    &tool_call_id,
                    &tool_name,
                    &metadata,
                )
                .await;
                if result.is_ok() {
                    notify_run_log(
                        &notifier,
                        RunLogNotification {
                            session_id,
                            event_type: "tool_call_metadata".into(),
                            entity_kind: Some("tool_call".into()),
                            entity_id: Some(tool_call_id),
                        },
                    );
                }
                let _ = reply.send(result);
            }
            Op::ResetFromUserChatItem {
                session_id,
                item_id,
                reply,
            } => {
                event_seqs.remove(&session_id);
                item_seqs.remove(&session_id);
                stream_items.retain(|key, _| key.session_id != session_id);
                let result = run_log_crud::reset_from_user_chat_item(&pool, &session_id, item_id)
                    .await
                    .map(|result| {
                        result.map(|result| ResetFromChatItemResult {
                            input_text: result.input_text,
                            user_message_index: result.user_message_index,
                            previous_preview: result.previous_preview,
                        })
                    });
                if result.is_ok() {
                    notify_run_log(
                        &notifier,
                        RunLogNotification {
                            session_id,
                            event_type: "reset_from_user_chat_item".into(),
                            entity_kind: Some("reset".into()),
                            entity_id: Some(item_id.to_string()),
                        },
                    );
                }
                let _ = reply.send(result);
            }
            Op::Flush(done) => {
                let _ = done.send(());
            }
        }
    }
}

fn notify_run_log(notifier: &Option<RunLogNotifier>, event: RunLogNotification) {
    if let Some(notifier) = notifier {
        notifier(event);
    }
}

fn entity_kind_for_event(event_type: &str) -> Option<&'static str> {
    match event_type {
        "user_message" | "synthetic_user_message" | "model_response" | "run_error" => {
            Some("timeline")
        }
        "tool_start" | "tool_result" => Some("tool_call"),
        "run_finished" | "run_interrupted" | "stop_requested" => Some("run"),
        _ => Some("event"),
    }
}

fn entity_id_for_event(event_type: &str, payload: &Value) -> Option<String> {
    match event_type {
        "tool_start" | "tool_result" => payload
            .get("tool_call_id")
            .and_then(Value::as_str)
            .map(ToString::to_string),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct StreamItemKey {
    session_id: String,
    run_id: String,
    turn: Option<i64>,
    kind: String,
}

struct MirrorEvent {
    source_event_id: i64,
    session_id: String,
    run_id: String,
    phase: String,
    generation_id: i64,
    reboot_depth: i64,
    event_type: String,
    turn: Option<i64>,
    payload: Value,
}

async fn mirror_event_to_read_model(
    pool: &SqlitePool,
    item_seqs: &mut HashMap<String, i64>,
    stream_items: &mut HashMap<StreamItemKey, i64>,
    event: MirrorEvent,
) {
    match event.event_type.as_str() {
        "user_message" | "synthetic_user_message" => {
            let is_synthetic = event.event_type == "synthetic_user_message";
            let text = event
                .payload
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let display_text = event
                .payload
                .get("input")
                .and_then(user_content_text_from_value)
                .unwrap_or_else(|| text.clone());
            if !is_synthetic {
                run_log_crud::update_session_preview(pool, &event.session_id, &text).await;
            }
            let _ = run_log_crud::insert_chat_item(
                pool,
                item_seqs,
                run_log_crud::NewChatItem {
                    session_id: &event.session_id,
                    run_id: &event.run_id,
                    source_event_id: Some(event.source_event_id),
                    kind: "message",
                    role: Some("user"),
                    turn: event.turn,
                    generation_id: event.generation_id,
                    reboot_depth: event.reboot_depth,
                    phase: &event.phase,
                    content: &display_text,
                    status: "complete",
                    tool_call_id: None,
                    stream_kind: None,
                    metadata: &event.payload,
                },
            )
            .await;
        }
        "model_response" => {
            let assistant = event
                .payload
                .get("assistant_text")
                .and_then(Value::as_str)
                .unwrap_or("");
            let reasoning = event
                .payload
                .get("reasoning")
                .and_then(Value::as_str)
                .unwrap_or("");
            if !reasoning.trim().is_empty() {
                complete_stream_or_insert(
                    pool,
                    item_seqs,
                    stream_items,
                    &event,
                    "reasoning",
                    reasoning,
                )
                .await;
            }
            if !assistant.trim().is_empty() {
                complete_stream_or_insert(
                    pool,
                    item_seqs,
                    stream_items,
                    &event,
                    "assistant",
                    assistant,
                )
                .await;
            }
        }
        "run_error" => {
            let message = event
                .payload
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Model request failed");
            let content = format!("Model request failed:\n\n{message}");
            let _ = run_log_crud::insert_chat_item(
                pool,
                item_seqs,
                run_log_crud::NewChatItem {
                    session_id: &event.session_id,
                    run_id: &event.run_id,
                    source_event_id: Some(event.source_event_id),
                    kind: "assistant",
                    role: Some("assistant"),
                    turn: event.turn,
                    generation_id: event.generation_id,
                    reboot_depth: event.reboot_depth,
                    phase: &event.phase,
                    content: &content,
                    status: "error",
                    tool_call_id: None,
                    stream_kind: None,
                    metadata: &event.payload,
                },
            )
            .await;
        }
        "tool_start" => {
            let tool_call_id = event
                .payload
                .get("tool_call_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let tool_name = event
                .payload
                .get("tool_name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let args = event
                .payload
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            let metadata = event
                .payload
                .get("metadata")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            let item_id = run_log_crud::insert_chat_item(
                pool,
                item_seqs,
                run_log_crud::NewChatItem {
                    session_id: &event.session_id,
                    run_id: &event.run_id,
                    source_event_id: Some(event.source_event_id),
                    kind: "tool",
                    role: None,
                    turn: event.turn,
                    generation_id: event.generation_id,
                    reboot_depth: event.reboot_depth,
                    phase: &event.phase,
                    content: &tool_name,
                    status: "running",
                    tool_call_id: Some(&tool_call_id),
                    stream_kind: None,
                    metadata: &event.payload,
                },
            )
            .await;
            if let Some(item_id) = item_id {
                run_log_crud::insert_tool_call_start(
                    pool,
                    &run_log_crud::NewEvent {
                        session_id: &event.session_id,
                        run_id: &event.run_id,
                        phase: &event.phase,
                        generation_id: event.generation_id,
                        reboot_depth: event.reboot_depth,
                        event_type: &event.event_type,
                        turn: event.turn,
                        payload: &event.payload,
                    },
                    item_id,
                    &tool_call_id,
                    &tool_name,
                    &args,
                    &metadata,
                    event.source_event_id,
                )
                .await;
            }
        }
        "tool_result" => {
            let tool_call_id = event
                .payload
                .get("tool_call_id")
                .and_then(Value::as_str)
                .unwrap_or("");
            let tool_name = event
                .payload
                .get("tool_name")
                .and_then(Value::as_str)
                .unwrap_or("");
            let ok = event
                .payload
                .get("ok")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let result = event
                .payload
                .get("result")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            run_log_crud::finish_tool_call(
                pool,
                &event.session_id,
                tool_call_id,
                tool_name,
                ok,
                &result,
                event.source_event_id,
            )
            .await;
        }
        _ => {}
    }
}

async fn complete_stream_or_insert(
    pool: &SqlitePool,
    item_seqs: &mut HashMap<String, i64>,
    stream_items: &mut HashMap<StreamItemKey, i64>,
    event: &MirrorEvent,
    stream_kind: &str,
    content: &str,
) {
    let key = StreamItemKey {
        session_id: event.session_id.clone(),
        run_id: event.run_id.clone(),
        turn: event.turn,
        kind: stream_kind.to_string(),
    };
    if let Some(item_id) = stream_items.remove(&key) {
        run_log_crud::complete_stream_item(
            pool,
            item_id,
            event.source_event_id,
            event.turn,
            event.generation_id,
            event.reboot_depth,
            &event.phase,
            content,
            &event.payload,
        )
        .await;
        return;
    }
    let role = if stream_kind == "assistant" {
        Some("assistant")
    } else {
        None
    };
    let _ = run_log_crud::insert_chat_item(
        pool,
        item_seqs,
        run_log_crud::NewChatItem {
            session_id: &event.session_id,
            run_id: &event.run_id,
            source_event_id: Some(event.source_event_id),
            kind: stream_kind,
            role,
            turn: event.turn,
            generation_id: event.generation_id,
            reboot_depth: event.reboot_depth,
            phase: &event.phase,
            content,
            status: "complete",
            tool_call_id: None,
            stream_kind: Some(stream_kind),
            metadata: &event.payload,
        },
    )
    .await;
}

async fn append_stream_chunk(
    pool: &SqlitePool,
    event_seqs: &mut HashMap<String, i64>,
    item_seqs: &mut HashMap<String, i64>,
    stream_items: &mut HashMap<StreamItemKey, i64>,
    event: StreamChunkEvent,
) -> Result<()> {
    let event_type = match event.kind.as_str() {
        "assistant" => "assistant_delta",
        _ => "reasoning_delta",
    };
    let payload = serde_json::json!({
        "turn": event.turn,
        "kind": event.kind,
        "delta": event.content,
    });
    let Some(source_event_id) = run_log_crud::insert_event(
        pool,
        event_seqs,
        run_log_crud::NewEvent {
            session_id: &event.session_id,
            run_id: &event.run_id,
            phase: &event.phase,
            generation_id: event.generation_id,
            reboot_depth: event.reboot_depth,
            event_type,
            turn: event.turn,
            payload: &payload,
        },
    )
    .await
    else {
        return Ok(());
    };
    let key = StreamItemKey {
        session_id: event.session_id.clone(),
        run_id: event.run_id.clone(),
        turn: event.turn,
        kind: event.kind.clone(),
    };
    let item_id = if let Some(item_id) = stream_items.get(&key).copied() {
        item_id
    } else {
        let role = if event.kind == "assistant" {
            Some("assistant")
        } else {
            None
        };
        let item_id = run_log_crud::insert_chat_item(
            pool,
            item_seqs,
            run_log_crud::NewChatItem {
                session_id: &event.session_id,
                run_id: &event.run_id,
                source_event_id: Some(source_event_id),
                kind: &event.kind,
                role,
                turn: event.turn,
                generation_id: event.generation_id,
                reboot_depth: event.reboot_depth,
                phase: &event.phase,
                content: "",
                status: "streaming",
                tool_call_id: None,
                stream_kind: Some(&event.kind),
                metadata: &Value::Null,
            },
        )
        .await
        .unwrap_or_default();
        stream_items.insert(key, item_id);
        item_id
    };
    run_log_crud::insert_stream_chunk(
        pool,
        item_id,
        &event.session_id,
        &event.run_id,
        source_event_id,
        &event.kind,
        &event.content,
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use sqlx::Row;

    #[tokio::test]
    async fn writes_session_and_ordered_events() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("runs.sqlite");
        let log = RunLog::init(&db).await.unwrap();
        let sid = "test-session".to_string();
        log.start_session(&sid, "hello", "main", 0);
        log.event(EventRecord {
            session_id: sid.clone(),
            run_id: "run-1".into(),
            event_type: "turn_start".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"turn": 1}),
        });
        log.event(EventRecord {
            session_id: sid.clone(),
            run_id: "run-1".into(),
            event_type: "turn_end".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"turn": 1}),
        });
        log.end_session(&sid, SessionStatus::Completed);
        log.flush().await;

        let count: i64 = sqlx::query("SELECT COUNT(*) AS c FROM events WHERE session_id = ?")
            .bind(&sid)
            .fetch_one(&log.pool)
            .await
            .unwrap()
            .try_get("c")
            .unwrap();
        assert_eq!(count, 2);
    }

    #[tokio::test]
    async fn notifier_fires_after_writer_commit() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("runs.sqlite");
        let seen = Arc::new(std::sync::Mutex::new(Vec::<RunLogNotification>::new()));
        let seen_for_notifier = seen.clone();
        let log = RunLog::init_with_notifier(
            &db,
            Some(Arc::new(move |event| {
                seen_for_notifier.lock().unwrap().push(event);
            })),
        )
        .await
        .unwrap();
        let sid = "notify-session".to_string();
        log.start_session(&sid, "hello", "main", 0);
        log.event(EventRecord {
            session_id: sid.clone(),
            run_id: "run-1".into(),
            event_type: "user_message".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"text": "hello"}),
        });
        log.flush().await;

        let timeline = log.load_chat_timeline(&sid, None, 10).await.unwrap();
        assert_eq!(timeline.len(), 1);
        assert_eq!(timeline[0].content, "hello");
        let events = seen.lock().unwrap();
        assert!(events.iter().any(|event| event.event_type == "user_message"
            && event.entity_kind.as_deref() == Some("timeline")));
    }

    #[tokio::test]
    async fn start_session_preserves_initial_user_text() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("runs.sqlite");
        let log = RunLog::init(&db).await.unwrap();
        let sid = "test-session".to_string();

        log.start_session(&sid, "first question", "main", 0);
        log.flush().await;
        log.start_session(&sid, "second question", "main", 0);
        log.flush().await;

        let session = log.get_session(&sid).await.unwrap().unwrap();
        assert_eq!(session.initial_user_text, "first question");
        assert_eq!(session.last_message_preview, "second question");
    }

    #[tokio::test]
    async fn writes_read_model_for_messages_streams_and_tools() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("runs.sqlite");
        let log = RunLog::init(&db).await.unwrap();
        let sid = "ui-session".to_string();
        log.start_session(&sid, "hello", "main", 0);
        log.event(EventRecord {
            session_id: sid.clone(),
            run_id: "run-1".into(),
            event_type: "user_message".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"text": "hello"}),
        });
        log.stream_chunk(StreamChunkEvent {
            session_id: sid.clone(),
            run_id: "run-1".into(),
            kind: "reasoning".into(),
            content: "think ".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
        });
        log.stream_chunk(StreamChunkEvent {
            session_id: sid.clone(),
            run_id: "run-1".into(),
            kind: "reasoning".into(),
            content: "more".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
        });
        log.event(EventRecord {
            session_id: sid.clone(),
            run_id: "run-1".into(),
            event_type: "tool_start".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"tool_call_id": "call_1", "tool_name": "read_file", "arguments": {"path": "README.md"}}),
        });
        log.event(EventRecord {
            session_id: sid.clone(),
            run_id: "run-1".into(),
            event_type: "tool_result".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"tool_call_id": "call_1", "tool_name": "read_file", "ok": true, "result": "done"}),
        });
        log.event(EventRecord {
            session_id: sid.clone(),
            run_id: "run-1".into(),
            event_type: "model_response".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({
                "assistant_text": "answer",
                "reasoning": "think more",
                "usage": {
                    "input_tokens": 100,
                    "output_tokens": 20,
                    "total_tokens": 120,
                    "cached_input_tokens": 0,
                    "cache_creation_input_tokens": 0,
                    "tool_use_prompt_tokens": 0,
                    "reasoning_tokens": 0,
                    "max_context_tokens": 1000,
                    "remaining_context_tokens": 880,
                    "remaining_context_percent": 88.0
                }
            }),
        });
        log.flush().await;

        let timeline = log.load_chat_timeline(&sid, None, 20).await.unwrap();
        let summary: Vec<(&str, &str, i64)> = timeline
            .iter()
            .map(|item| (item.kind.as_str(), item.content.as_str(), item.item_seq))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("message", "hello", 1),
                ("reasoning", "think more", 2),
                ("tool", "read_file", 3),
                ("assistant", "answer", 4),
            ]
        );
        assert!(
            timeline
                .iter()
                .any(|item| item.role.as_deref() == Some("user"))
        );
        assert!(
            timeline
                .iter()
                .any(|item| item.role.as_deref() == Some("user") && item.turn == Some(1))
        );
        assert!(timeline.iter().any(|item| item.kind == "reasoning"
            && item.content == "think more"
            && item.turn == Some(1)));
        assert!(
            timeline
                .iter()
                .any(|item| item.kind == "assistant" && item.content == "answer")
        );
        let assistant_item = timeline
            .iter()
            .find(|item| item.kind == "assistant" && item.content == "answer")
            .unwrap();
        assert_eq!(assistant_item.metadata["usage"]["input_tokens"], 100);
        assert_eq!(
            assistant_item.metadata["usage"]["remaining_context_tokens"],
            880
        );
        let tool_item = timeline.iter().find(|item| item.kind == "tool").unwrap();
        assert_eq!(tool_item.status, "success");

        let chunks = log
            .load_stream_chunks(
                timeline
                    .iter()
                    .find(|item| item.kind == "reasoning")
                    .unwrap()
                    .id,
                None,
            )
            .await
            .unwrap();
        assert_eq!(chunks.len(), 2);
        assert!(chunks.iter().all(|chunk| chunk.run_id == "run-1"));
        assert_eq!(chunks[0].chunk_seq, 1);
        assert_eq!(chunks[1].chunk_seq, 2);
    }

    #[tokio::test]
    async fn timeline_initial_load_returns_latest_window() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("runs.sqlite");
        let log = RunLog::init(&db).await.unwrap();
        let sid = "long-session".to_string();
        log.start_session(&sid, "hello", "main", 0);
        for idx in 1..=1_200 {
            log.event(EventRecord {
                session_id: sid.clone(),
                run_id: "run-1".into(),
                event_type: "user_message".into(),
                turn: Some(idx),
                generation_id: 0,
                reboot_depth: 0,
                phase: "main".into(),
                payload: json!({"text": format!("message-{idx}")}),
            });
        }
        log.flush().await;

        let timeline = log.load_chat_timeline(&sid, None, 1_000).await.unwrap();
        assert_eq!(timeline.len(), 1_000);
        assert_eq!(timeline.first().unwrap().item_seq, 201);
        assert_eq!(timeline.first().unwrap().content, "message-201");
        assert_eq!(timeline.last().unwrap().item_seq, 1_200);
        assert_eq!(timeline.last().unwrap().content, "message-1200");

        let incremental = log
            .load_chat_timeline(&sid, Some(1_195), 1_000)
            .await
            .unwrap();
        assert_eq!(incremental.len(), 5);
        assert_eq!(incremental.first().unwrap().item_seq, 1_196);
        assert_eq!(incremental.last().unwrap().item_seq, 1_200);

        let older = log
            .load_chat_timeline_before(&sid, timeline.first().unwrap().item_seq, 200)
            .await
            .unwrap();
        assert_eq!(older.len(), 200);
        assert_eq!(older.first().unwrap().item_seq, 1);
        assert_eq!(older.first().unwrap().content, "message-1");
        assert_eq!(older.last().unwrap().item_seq, 200);
        assert_eq!(older.last().unwrap().content, "message-200");
    }

    #[tokio::test]
    async fn separates_stream_items_by_run_and_turn() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("runs.sqlite");
        let log = RunLog::init(&db).await.unwrap();
        let sid = "split-session".to_string();
        log.start_session(&sid, "hello", "main", 0);
        for (run_id, turn, content) in [
            ("run-1", Some(1), "first"),
            ("run-2", Some(1), "second"),
            ("run-2", Some(2), "third"),
        ] {
            log.stream_chunk(StreamChunkEvent {
                session_id: sid.clone(),
                run_id: run_id.into(),
                kind: "reasoning".into(),
                content: content.into(),
                turn,
                generation_id: 0,
                reboot_depth: 0,
                phase: "main".into(),
            });
        }
        log.flush().await;

        let timeline = log.load_chat_timeline(&sid, None, 20).await.unwrap();
        let reasoning: Vec<(&str, Option<i64>, &str)> = timeline
            .iter()
            .filter(|item| item.kind == "reasoning")
            .map(|item| (item.run_id.as_str(), item.turn, item.content.as_str()))
            .collect();
        assert_eq!(
            reasoning,
            vec![
                ("run-1", Some(1), "first"),
                ("run-2", Some(1), "second"),
                ("run-2", Some(2), "third"),
            ]
        );
    }

    #[tokio::test]
    async fn mirrors_run_error_as_assistant_error_item() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("runs.sqlite");
        let log = RunLog::init(&db).await.unwrap();
        let sid = "error-session".to_string();
        log.start_session(&sid, "hello", "main", 0);
        log.event(EventRecord {
            session_id: sid.clone(),
            run_id: "run-1".into(),
            event_type: "user_message".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"text": "hello"}),
        });
        log.event(EventRecord {
            session_id: sid.clone(),
            run_id: "run-1".into(),
            event_type: "run_error".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"status": "error", "message": "No endpoints found that support image input"}),
        });
        log.flush().await;

        let timeline = log.load_chat_timeline(&sid, None, 20).await.unwrap();
        let error_item = timeline
            .iter()
            .find(|item| item.status == "error")
            .expect("run_error should create a timeline item");
        assert_eq!(error_item.kind, "assistant");
        assert_eq!(error_item.role.as_deref(), Some("assistant"));
        assert!(error_item.content.contains("No endpoints found"));
        assert_eq!(error_item.item_seq, 2);
    }

    #[tokio::test]
    async fn reset_from_user_chat_item_deletes_that_item_and_later_timeline() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("runs.sqlite");
        let log = RunLog::init(&db).await.unwrap();
        let sid = "reset-session".to_string();
        log.start_session(&sid, "first", "main", 0);
        for (run_id, text, answer) in [
            ("run-1", "first", "answer one"),
            ("run-2", "second", "answer two"),
        ] {
            log.event(EventRecord {
                session_id: sid.clone(),
                run_id: run_id.into(),
                event_type: "user_message".into(),
                turn: Some(1),
                generation_id: 0,
                reboot_depth: 0,
                phase: "main".into(),
                payload: json!({"text": text}),
            });
            log.event(EventRecord {
                session_id: sid.clone(),
                run_id: run_id.into(),
                event_type: "model_response".into(),
                turn: Some(1),
                generation_id: 0,
                reboot_depth: 0,
                phase: "main".into(),
                payload: json!({"assistant_text": answer, "reasoning": ""}),
            });
        }
        log.flush().await;
        let timeline = log.load_chat_timeline(&sid, None, 20).await.unwrap();
        let second_user = timeline
            .iter()
            .find(|item| item.role.as_deref() == Some("user") && item.content == "second")
            .unwrap();

        let reset = log
            .reset_from_user_chat_item(&sid, second_user.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reset.input_text, "second");
        assert_eq!(reset.user_message_index, 2);
        assert_eq!(reset.previous_preview, "first");

        let timeline = log.load_chat_timeline(&sid, None, 20).await.unwrap();
        let summary: Vec<&str> = timeline.iter().map(|item| item.content.as_str()).collect();
        assert_eq!(summary, vec!["first", "answer one"]);
        let event_count: i64 = sqlx::query("SELECT COUNT(*) AS c FROM events WHERE session_id = ?")
            .bind(&sid)
            .fetch_one(&log.pool)
            .await
            .unwrap()
            .get("c");
        assert_eq!(event_count, 2);
    }

    #[tokio::test]
    async fn synthetic_user_messages_are_visible_but_not_resettable() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("runs.sqlite");
        let log = RunLog::init(&db).await.unwrap();
        let sid = "synthetic-reset-session".to_string();
        log.start_session(&sid, "first", "main", 0);
        log.event(EventRecord {
            session_id: sid.clone(),
            run_id: "run-1".into(),
            event_type: "user_message".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"text": "first"}),
        });
        log.event(EventRecord {
            session_id: sid.clone(),
            run_id: "run-1".into(),
            event_type: "synthetic_user_message".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"text": "synthetic image", "synthetic": true, "source": "tool"}),
        });
        log.event(EventRecord {
            session_id: sid.clone(),
            run_id: "run-2".into(),
            event_type: "user_message".into(),
            turn: Some(1),
            generation_id: 0,
            reboot_depth: 0,
            phase: "main".into(),
            payload: json!({"text": "second"}),
        });
        log.flush().await;

        let timeline = log.load_chat_timeline(&sid, None, 20).await.unwrap();
        let synthetic = timeline
            .iter()
            .find(|item| item.content == "synthetic image")
            .expect("synthetic user message should be mirrored to the timeline");
        assert_eq!(synthetic.role.as_deref(), Some("user"));
        assert_eq!(synthetic.metadata["synthetic"].as_bool(), Some(true));
        assert!(
            log.reset_from_user_chat_item(&sid, synthetic.id)
                .await
                .unwrap()
                .is_none()
        );

        let second_user = timeline
            .iter()
            .find(|item| item.content == "second")
            .expect("second user message should exist");
        let reset = log
            .reset_from_user_chat_item(&sid, second_user.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reset.user_message_index, 2);
        assert_eq!(reset.previous_preview, "first");
    }
}
