use chrono::Utc;
use sqlx::SqlitePool;

use crate::database::model::{AgentPlanData, AgentPlanItem, row_to_agent_plan};

impl AgentPlanData {
    pub async fn find_optional(
        pool: &SqlitePool,
        session_id: &str,
    ) -> anyhow::Result<Option<Self>> {
        let row = sqlx::query(
            "SELECT session_id, run_id, version, explanation, items_json, updated_at FROM agent_plan WHERE session_id = ?",
        ).bind(session_id).fetch_optional(pool).await?;
        row.map(row_to_agent_plan).transpose()
    }

    pub async fn replace(
        pool: &SqlitePool,
        session_id: &str,
        run_id: &str,
        explanation: Option<&str>,
        items: &[AgentPlanItem],
    ) -> anyhow::Result<Self> {
        crate::run_id::validate_runtime_run_id(run_id)?;
        let row = sqlx::query(
            r#"
            INSERT INTO agent_plan (session_id, run_id, version, explanation, items_json, updated_at)
            VALUES (?, ?, 1, ?, ?, ?)
            ON CONFLICT(session_id) DO UPDATE SET
                run_id = excluded.run_id,
                version = agent_plan.version + 1,
                explanation = excluded.explanation,
                items_json = excluded.items_json,
                updated_at = excluded.updated_at
            RETURNING session_id, run_id, version, explanation, items_json, updated_at
            "#,
        )
        .bind(session_id)
        .bind(run_id)
        .bind(explanation)
        .bind(serde_json::to_string(items)?)
        .bind(Utc::now().to_rfc3339())
        .fetch_one(pool)
        .await?;
        row_to_agent_plan(row)
    }
}
