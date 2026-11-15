//! Durable, disposable stream deltas. Publication follows the SQLite receipt.
use super::reader::{ConversationWatermark, snapshot_on};
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use dolores_core::agent::RecordedMessage;
use rig_core::message::{AssistantContent, AssistantMessage, Message, Reasoning, StopReason};
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqliteConnection, SqlitePool};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum StreamContent {
    Text(rig_core::message::Text),
    ReasoningDelta {
        id: Option<String>,
        reasoning: String,
    },
}

#[derive(Serialize, Deserialize)]
struct Cursor {
    generation: String,
    work: String,
    position: i64,
}
pub struct PreviewPage {
    pub source: ConversationWatermark,
    pub parts: Vec<StreamContent>,
    pub cursor: Option<String>,
    pub reset: bool,
}
pub fn message_id(work: &str) -> String {
    uuid::Uuid::new_v5(
        &uuid::Uuid::NAMESPACE_URL,
        format!("dolores:model-work:{work}").as_bytes(),
    )
    .to_string()
}
pub async fn append(pool: &SqlitePool, work: &str, chunk: &StreamContent) -> Result<()> {
    let result=sqlx::query("INSERT INTO preview_chunks(work_id,chunk_json) SELECT ?,? WHERE EXISTS(SELECT 1 FROM work_records WHERE work_id=? AND settled_commit_seq IS NULL)")
        .bind(work).bind(serde_json::to_string(chunk)?).bind(work).execute(pool).await?;
    ensure!(
        result.rows_affected() == 1,
        "stream work is already settled"
    );
    Ok(())
}
pub async fn page(pool: &SqlitePool, cursor: Option<&str>) -> Result<PreviewPage> {
    let mut tx = pool.begin().await?;
    let page = page_on(&mut tx, cursor).await?;
    tx.commit().await?;
    Ok(page)
}
pub async fn page_on(
    connection: &mut SqliteConnection,
    cursor: Option<&str>,
) -> Result<PreviewPage> {
    let snapshot = snapshot_on(connection).await?;
    let source = ConversationWatermark {
        generation: snapshot.generation.clone(),
        commit_seq: snapshot.as_of_commit,
    };
    let generation = snapshot.generation;
    let work:Option<String>=sqlx::query_scalar("SELECT w.work_id FROM work_records w WHERE w.kind='model' AND w.settled_commit_seq IS NULL ORDER BY w.planned_commit_seq DESC LIMIT 1").fetch_optional(&mut *connection).await?;
    let Some(work) = work else {
        return Ok(PreviewPage {
            source,
            parts: vec![],
            cursor: None,
            reset: true,
        });
    };
    let old = cursor
        .and_then(|c| URL_SAFE_NO_PAD.decode(c).ok())
        .and_then(|v| serde_json::from_slice::<Cursor>(&v).ok());
    let valid = old
        .as_ref()
        .is_some_and(|c| c.generation == generation && c.work == work);
    let position = if valid {
        old.as_ref().unwrap().position
    } else {
        0
    };
    let rows=sqlx::query("SELECT cursor,chunk_json FROM preview_chunks WHERE work_id=? AND cursor>? ORDER BY cursor LIMIT 256").bind(&work).bind(position).fetch_all(&mut *connection).await?;
    let mut next = position;
    let mut parts = vec![];
    for row in rows {
        next = row.get(0);
        parts.push(serde_json::from_str(row.get(1))?);
    }
    let cursor = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&Cursor {
        generation,
        work,
        position: next,
    })?);
    Ok(PreviewPage {
        source,
        parts,
        cursor: Some(cursor),
        reset: !valid,
    })
}
pub async fn abandoned(pool: &SqlitePool, work: &str) -> Result<Option<RecordedMessage>> {
    let chunks: Vec<String> =
        sqlx::query_scalar("SELECT chunk_json FROM preview_chunks WHERE work_id=? ORDER BY cursor")
            .bind(work)
            .fetch_all(pool)
            .await?;
    let mut parts = vec![];
    for chunk in chunks {
        match serde_json::from_str::<StreamContent>(&chunk)? {
            StreamContent::Text(text) => match parts.last_mut() {
                Some(AssistantContent::Text(last)) => last.text.push_str(&text.text),
                _ => parts.push(AssistantContent::Text(text)),
            },
            StreamContent::ReasoningDelta { reasoning, .. } => match parts.last_mut() {
                Some(AssistantContent::Reasoning(last)) => last.text.push_str(&reasoning),
                _ => parts.push(AssistantContent::Reasoning(Reasoning::new(reasoning))),
            },
        }
    }
    if parts.is_empty() {
        return Ok(None);
    }
    let mut assistant = AssistantMessage::new(parts);
    assistant.stop = Some(StopReason::Aborted("process lost during response".into()));
    let mut record = RecordedMessage::from(Message::Assistant(assistant));
    record.id = message_id(work);
    record.metadata = serde_json::json!({"runtime_work_id":work,"protocol":{"version":1,"partial":true},"process_lost":true});
    Ok(Some(record))
}
