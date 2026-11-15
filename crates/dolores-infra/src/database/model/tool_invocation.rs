use crate::tools::{ToolOrigin, ToolOutput, runtime::WorkSnapshot};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use sqlx::{QueryBuilder, Sqlite, SqlitePool};
use std::collections::HashMap;

/// The worker's actual outcome, independent of whether its observer is still waiting.
/// Conversation messages retain what the model observed at the time.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolInvocationData {
    pub runtime_id: String,
    pub origin: ToolOrigin,
    pub work: WorkSnapshot,
    pub outcome: Result<ToolOutput, String>,
}

impl ToolInvocationData {
    pub(crate) async fn save(&self, pool: &SqlitePool) -> Result<()> {
        let _files = crate::storage::conversation::files::lock(pool).await?;
        let mut transaction = pool.begin().await?;
        let mut value = serde_json::to_value(self)?;
        let mut dependencies = vec![];
        if let Some(parts) = value.pointer_mut("/outcome/Ok/Content") {
            let (encoded, refs) = crate::storage::conversation::codec::encode_value(
                &mut transaction,
                serde_json::json!({"content":parts}),
            )
            .await?;
            *parts = encoded["content"].clone();
            dependencies = refs;
        }
        let payload =
            crate::storage::conversation::resources::put_json(&mut transaction, &value).await?;
        for (_, file) in dependencies {
            crate::storage::conversation::resources::link(&mut transaction, &payload, &file)
                .await?;
        }
        let previous: Option<String> =
            sqlx::query_scalar("SELECT payload_hash FROM tool_invocations WHERE invocation_id=?")
                .bind(&self.work.invocation_id)
                .fetch_optional(&mut *transaction)
                .await?;
        if let Some(previous) = previous {
            anyhow::ensure!(
                previous == payload,
                "actual execution evidence is immutable"
            );
            return Ok(());
        }
        let sequence:i64=sqlx::query_scalar("UPDATE session_meta SET last_commit_seq=last_commit_seq+1 WHERE singleton=1 RETURNING last_commit_seq").fetch_one(&mut *transaction).await?;
        sqlx::query("INSERT INTO commits VALUES(?,?,?,1,'[]',?)")
            .bind(sequence)
            .bind(format!("evidence:{}", self.work.invocation_id))
            .bind(&payload)
            .bind(chrono::Utc::now().to_rfc3339())
            .execute(&mut *transaction)
            .await?;
        let closed: Vec<String> = sqlx::query_scalar("UPDATE agent_input_request SET status='interrupted', resolved_at=? WHERE invocation_id=? AND status='pending' RETURNING id")
            .bind(chrono::Utc::now().to_rfc3339()).bind(&self.work.invocation_id).fetch_all(&mut *transaction).await?;
        sqlx::query(
            "INSERT INTO tool_invocations (invocation_id, request_id, tool_call_id, payload_hash,commit_seq)
             VALUES (?, ?, ?, ?,?) ON CONFLICT(invocation_id) DO NOTHING",
        )
        .bind(&self.work.invocation_id)
        .bind(&self.work.request_id)
        .bind(&self.work.tool_call_id)
        .bind(payload).bind(sequence)
        .execute(&mut *transaction)
        .await?;
        sqlx::query("INSERT INTO outbox(commit_seq) VALUES(?)")
            .bind(sequence)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        for id in closed {
            crate::events::notify::service_notify(
                crate::events::notify::ServiceNotification::agent_input_request_changed(
                    &self.work.scope_id,
                    &id,
                ),
            );
        }
        Ok(())
    }

    pub async fn find_for_call(
        pool: &SqlitePool,
        request_id: &str,
        tool_call_id: &str,
    ) -> Result<Option<Self>> {
        let record: Option<String> = sqlx::query_scalar(
            "SELECT payload_hash FROM tool_invocations WHERE request_id = ? AND tool_call_id = ?
             ORDER BY commit_seq DESC LIMIT 1",
        )
        .bind(request_id)
        .bind(tool_call_id)
        .fetch_optional(pool)
        .await?;
        if let Some(hash) = record {
            Ok(Some(Self::load(pool, &hash).await?))
        } else {
            Ok(None)
        }
    }

    async fn load(pool: &SqlitePool, hash: &str) -> Result<Self> {
        let mut connection = pool.acquire().await?;
        let mut value: serde_json::Value =
            crate::storage::conversation::resources::json_on(&mut connection, hash).await?;
        normalize_legacy_output(&mut value)?;
        if let Some(parts) = value.pointer_mut("/outcome/Ok/Content") {
            let restored = crate::storage::conversation::codec::decode_value(
                &mut connection,
                serde_json::json!({"content":parts}),
            )
            .await?;
            *parts = restored["content"].clone();
        }
        Ok(serde_json::from_value(value)?)
    }

    pub async fn find_many(pool: &SqlitePool, ids: &[String]) -> Result<HashMap<String, Self>> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let mut query = QueryBuilder::<Sqlite>::new(
            "SELECT payload_hash FROM tool_invocations WHERE invocation_id IN (",
        );
        let mut values = query.separated(",");
        for id in ids {
            values.push_bind(id);
        }
        values.push_unseparated(")");
        let hashes = query.build_query_scalar::<String>().fetch_all(pool).await?;
        let mut result = HashMap::new();
        for hash in hashes {
            let record: Self = Self::load(pool, &hash).await?;
            result.insert(record.work.invocation_id.clone(), record);
        }
        Ok(result)
    }
}

/// Read old evidence without restoring a writable synthetic-message API. The
/// original evidence bytes remain immutable in FileStore; canonical historical
/// user observations are already retained in the message log.
fn normalize_legacy_output(value: &mut serde_json::Value) -> Result<()> {
    use rig_core::message::{Message, ToolResultContent, UserContent};
    let Some(legacy) = value.pointer("/outcome/Ok/WithSyntheticUserMessages") else {
        return Ok(());
    };
    let mut content = vec![serde_json::from_value::<ToolResultContent>(
        legacy["result"].clone(),
    )?];
    for message in serde_json::from_value::<Vec<Message>>(legacy["messages"].clone())? {
        if let Message::User { content: parts } = message {
            for part in parts {
                match part {
                    UserContent::Text(text) => content.push(ToolResultContent::Text(text)),
                    UserContent::Image(image) => content.push(ToolResultContent::Image(image)),
                    _ => anyhow::bail!("unsupported legacy synthetic evidence content"),
                }
            }
        }
    }
    value["outcome"]["Ok"] = serde_json::json!({"Content":content});
    Ok(())
}

#[cfg(test)]
mod legacy_tests {
    use super::*;
    #[test]
    fn legacy_synthetic_evidence_remains_readable_without_a_legacy_writer() {
        let mut value = serde_json::json!({"outcome":{"Ok":{"WithSyntheticUserMessages":{"result":{"type":"text","text":"captured"},"messages":[{"role":"user","content":[{"type":"image","data":{"type":"base64","value":"cG5n"},"media_type":"png"}]}]}}}});
        normalize_legacy_output(&mut value).unwrap();
        let output: ToolOutput = serde_json::from_value(value["outcome"]["Ok"].clone()).unwrap();
        assert_eq!(output.result().len(), 2);
        assert!(matches!(
            &output.result()[1],
            rig_core::message::ToolResultContent::Image(_)
        ));
    }
}
