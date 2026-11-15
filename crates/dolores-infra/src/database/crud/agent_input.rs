use chrono::Utc;
use serde_json::Value;
use sqlx::SqlitePool;

use crate::database::model::{
    AgentInputRequestData, AgentInputRequestStatus, row_to_agent_input_request,
};

impl AgentInputRequestData {
    pub async fn find_optional(pool: &SqlitePool, id: &str) -> anyhow::Result<Option<Self>> {
        let row = sqlx::query(
            r#"
            SELECT id, session_id, run_id, tool_call_id, invocation_id, questions_json, answer_json,
                   status, created_at, resolved_at, expires_at
            FROM agent_input_request
            WHERE id = ?
            "#,
        )
        .bind(id)
        .fetch_optional(pool)
        .await?;
        row.map(row_to_agent_input_request).transpose()
    }

    pub async fn list_pending(pool: &SqlitePool, session_id: &str) -> anyhow::Result<Vec<Self>> {
        let rows = sqlx::query(
            r#"
            SELECT id, session_id, run_id, tool_call_id, invocation_id, questions_json, answer_json,
                   status, created_at, resolved_at, expires_at
            FROM agent_input_request
            WHERE session_id = ? AND status = 'pending'
            ORDER BY created_at ASC, id ASC
            "#,
        )
        .bind(session_id)
        .fetch_all(pool)
        .await?;
        rows.into_iter().map(row_to_agent_input_request).collect()
    }

    pub async fn transition_pending(
        pool: &SqlitePool,
        id: &str,
        status: AgentInputRequestStatus,
        answer: Option<&Value>,
    ) -> anyhow::Result<bool> {
        if !status.is_terminal() {
            anyhow::bail!("agent input request transition must have a terminal status");
        }
        if status == AgentInputRequestStatus::Answered && answer.is_none() {
            anyhow::bail!("answered agent input request must include an answer");
        }
        if status != AgentInputRequestStatus::Answered && answer.is_some() {
            anyhow::bail!("only answered agent input requests may include an answer");
        }
        let result = sqlx::query(
            r#"
            UPDATE agent_input_request
            SET status = ?, answer_json = ?, resolved_at = ?
            WHERE id = ? AND status = 'pending'
            "#,
        )
        .bind(status.as_str())
        .bind(answer.map(serde_json::to_string).transpose()?)
        .bind(Utc::now().to_rfc3339())
        .bind(id)
        .execute(pool)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    pub async fn interrupt_pending(
        pool: &SqlitePool,
        session_id: &str,
    ) -> anyhow::Result<Vec<String>> {
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM agent_input_request WHERE session_id = ? AND status = 'pending'",
        )
        .bind(session_id)
        .fetch_all(pool)
        .await?;
        if ids.is_empty() {
            return Ok(ids);
        }
        sqlx::query(
            r#"
            UPDATE agent_input_request
            SET status = 'interrupted', resolved_at = ?
            WHERE session_id = ? AND status = 'pending'
            "#,
        )
        .bind(Utc::now().to_rfc3339())
        .bind(session_id)
        .execute(pool)
        .await?;
        Ok(ids)
    }
}
