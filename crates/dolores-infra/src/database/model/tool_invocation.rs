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
    pub(crate) async fn create_schema(pool: &SqlitePool) -> Result<()> {
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS tool_invocations (
                invocation_id TEXT PRIMARY KEY NOT NULL,
                request_id TEXT NOT NULL,
                tool_call_id TEXT NOT NULL,
                record_json TEXT NOT NULL
            )",
        )
        .execute(pool)
        .await?;
        sqlx::query(
            "CREATE INDEX IF NOT EXISTS idx_tool_invocations_request_call
             ON tool_invocations(request_id, tool_call_id)",
        )
        .execute(pool)
        .await?;
        Ok(())
    }

    pub(crate) async fn save(&self, pool: &SqlitePool) -> Result<()> {
        sqlx::query(
            "INSERT INTO tool_invocations (invocation_id, request_id, tool_call_id, record_json)
             VALUES (?, ?, ?, ?)",
        )
        .bind(&self.work.invocation_id)
        .bind(&self.work.request_id)
        .bind(&self.work.tool_call_id)
        .bind(serde_json::to_string(self)?)
        .execute(pool)
        .await?;
        Ok(())
    }

    pub async fn find_for_call(
        pool: &SqlitePool,
        request_id: &str,
        tool_call_id: &str,
    ) -> Result<Option<Self>> {
        let record: Option<String> = sqlx::query_scalar(
            "SELECT record_json FROM tool_invocations WHERE request_id = ? AND tool_call_id = ?
             ORDER BY rowid DESC LIMIT 1",
        )
        .bind(request_id)
        .bind(tool_call_id)
        .fetch_optional(pool)
        .await?;
        record
            .map(|record| serde_json::from_str(&record).map_err(Into::into))
            .transpose()
    }

    pub async fn find_many(pool: &SqlitePool, ids: &[String]) -> Result<HashMap<String, Self>> {
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let mut query = QueryBuilder::<Sqlite>::new(
            "SELECT record_json FROM tool_invocations WHERE invocation_id IN (",
        );
        let mut values = query.separated(",");
        for id in ids {
            values.push_bind(id);
        }
        values.push_unseparated(")");
        query
            .build_query_scalar::<String>()
            .fetch_all(pool)
            .await?
            .into_iter()
            .map(|json| {
                let record: Self = serde_json::from_str(&json)?;
                Ok((record.work.invocation_id.clone(), record))
            })
            .collect()
    }
}
