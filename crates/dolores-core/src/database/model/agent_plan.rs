use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{Encode, Row, Sqlite, SqlitePool, Type};
use std::borrow::Borrow;
use std::fmt::{Display, Formatter};

use crate::database::model::Table;

const AGENT_PLAN_SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS agent_plan (
    session_id TEXT PRIMARY KEY NOT NULL,
    run_id TEXT NOT NULL CHECK (length(run_id) > 0),
    version INTEGER NOT NULL,
    explanation TEXT,
    items_json TEXT NOT NULL,
    updated_at TEXT NOT NULL
)
"#;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentPlanItemStatus {
    Pending,
    InProgress,
    Completed,
}

impl Display for AgentPlanItemStatus {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct AgentPlanItem {
    pub step: String,
    pub status: AgentPlanItemStatus,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct AgentPlanData {
    pub session_id: String,
    pub run_id: String,
    pub version: i64,
    pub explanation: Option<String>,
    pub items: Vec<AgentPlanItem>,
    pub updated_at: DateTime<Utc>,
}

impl Table for AgentPlanData {
    type PrimaryKey = String;

    fn table_name() -> &'static str {
        "agent_plan"
    }

    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query(AGENT_PLAN_SCHEMA_SQL).execute(pool).await?;
        migrate_agent_plan_run_id(pool).await?;
        sqlx::query(
            r#"
            CREATE INDEX IF NOT EXISTS idx_agent_plan_run_id
            ON agent_plan(run_id)
            "#,
        )
        .execute(pool)
        .await?;
        Ok(())
    }

    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
        crate::run_id::validate_runtime_run_id(&self.run_id)?;
        sqlx::query(
            r#"
            INSERT INTO agent_plan (session_id, run_id, version, explanation, items_json, updated_at)
            VALUES (?, ?, ?, ?, ?, ?)
            ON CONFLICT(session_id) DO UPDATE SET
                run_id = excluded.run_id,
                version = excluded.version,
                explanation = excluded.explanation,
                items_json = excluded.items_json,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&self.session_id)
        .bind(&self.run_id)
        .bind(self.version)
        .bind(&self.explanation)
        .bind(serde_json::to_string(&self.items)?)
        .bind(self.updated_at.to_rfc3339())
        .execute(pool)
        .await?;
        Ok(self.session_id.clone())
    }

    async fn find_by_id<Q>(pool: &SqlitePool, id: &Q) -> anyhow::Result<Self>
    where
        Self::PrimaryKey: Borrow<Q>,
        Q: ?Sized + Sync + Display,
        for<'q> &'q Q: Encode<'q, Sqlite> + Type<Sqlite>,
    {
        let row = sqlx::query(
            "SELECT session_id, run_id, version, explanation, items_json, updated_at FROM agent_plan WHERE session_id = ?",
        ).bind(id).fetch_one(pool).await?;
        row_to_agent_plan(row)
    }

    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM agent_plan WHERE session_id = ?")
            .bind(&self.session_id)
            .execute(pool)
            .await?;
        Ok(())
    }
}

pub(crate) fn row_to_agent_plan(row: sqlx::sqlite::SqliteRow) -> anyhow::Result<AgentPlanData> {
    let items_json: String = row.try_get("items_json")?;
    Ok(AgentPlanData {
        session_id: row.try_get("session_id")?,
        run_id: row.try_get("run_id")?,
        version: row.try_get("version")?,
        explanation: row.try_get("explanation")?,
        items: serde_json::from_str(&items_json)?,
        updated_at: row.try_get::<String, _>("updated_at")?.parse()?,
    })
}

async fn migrate_agent_plan_run_id(pool: &SqlitePool) -> anyhow::Result<()> {
    let columns = sqlx::query("PRAGMA table_info(agent_plan)")
        .fetch_all(pool)
        .await?;
    let run_id_column = columns.iter().find(|row| {
        row.try_get::<String, _>("name")
            .is_ok_and(|name| name == "run_id")
    });
    let is_target_schema = run_id_column.is_some_and(|row| {
        let required = row.try_get::<i64, _>("notnull").unwrap_or_default() == 1;
        let has_default = row
            .try_get::<Option<String>, _>("dflt_value")
            .ok()
            .flatten()
            .is_some();
        required && !has_default
    });
    if is_target_schema {
        return Ok(());
    }

    let has_run_id = run_id_column.is_some();
    let mut transaction = pool.begin().await?;
    sqlx::query("DROP TABLE IF EXISTS agent_plan_run_id_migration")
        .execute(&mut *transaction)
        .await?;
    let create_migration_table_sql = AGENT_PLAN_SCHEMA_SQL.replace(
        "CREATE TABLE IF NOT EXISTS agent_plan",
        "CREATE TABLE agent_plan_run_id_migration",
    );
    sqlx::query(sqlx::AssertSqlSafe(create_migration_table_sql))
        .execute(&mut *transaction)
        .await?;
    let copy_sql = if has_run_id {
        r#"
        INSERT INTO agent_plan_run_id_migration
            (session_id, run_id, version, explanation, items_json, updated_at)
        SELECT session_id,
               CASE WHEN run_id IS NULL OR trim(run_id) = '' THEN ? ELSE run_id END,
               version, explanation, items_json, updated_at
        FROM agent_plan
        "#
    } else {
        r#"
        INSERT INTO agent_plan_run_id_migration
            (session_id, run_id, version, explanation, items_json, updated_at)
        SELECT session_id, ?, version, explanation, items_json, updated_at
        FROM agent_plan
        "#
    };
    sqlx::query(copy_sql)
        .bind(crate::run_id::LEGACY_UNASSIGNED_RUN_ID)
        .execute(&mut *transaction)
        .await?;
    sqlx::query("DROP TABLE agent_plan")
        .execute(&mut *transaction)
        .await?;
    sqlx::query("ALTER TABLE agent_plan_run_id_migration RENAME TO agent_plan")
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::crud::open_sqlite_pool;

    #[tokio::test]
    async fn fresh_schema_requires_run_id_without_a_default() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&tmp.path().join("session.sqlite"))
            .await
            .unwrap();
        AgentPlanData::create_schema(&pool).await.unwrap();
        let columns = sqlx::query("PRAGMA table_info(agent_plan)")
            .fetch_all(&pool)
            .await
            .unwrap();
        let run_id = columns
            .iter()
            .find(|row| row.get::<String, _>("name") == "run_id")
            .unwrap();
        assert_eq!(run_id.get::<i64, _>("notnull"), 1);
        assert_eq!(run_id.get::<Option<String>, _>("dflt_value"), None);

        let result = sqlx::query(
            "INSERT INTO agent_plan (session_id, version, items_json, updated_at) VALUES ('session-1', 1, '[]', ?)",
        )
        .bind(Utc::now().to_rfc3339())
        .execute(&pool)
        .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn legacy_schema_migrates_existing_plan_to_the_reserved_run_id() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&tmp.path().join("legacy.sqlite"))
            .await
            .unwrap();
        sqlx::query(
            r#"
            CREATE TABLE agent_plan (
                session_id TEXT PRIMARY KEY NOT NULL,
                version INTEGER NOT NULL,
                explanation TEXT,
                items_json TEXT NOT NULL,
                updated_at TEXT NOT NULL
            )
            "#,
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO agent_plan (session_id, version, items_json, updated_at) VALUES ('session-1', 4, '[]', ?)",
        )
        .bind(Utc::now().to_rfc3339())
        .execute(&pool)
        .await
        .unwrap();

        AgentPlanData::create_schema(&pool).await.unwrap();

        let migrated: (String, i64, String) =
            sqlx::query_as("SELECT session_id, version, run_id FROM agent_plan")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(migrated.0, "session-1");
        assert_eq!(migrated.1, 4);
        assert_eq!(migrated.2, crate::run_id::LEGACY_UNASSIGNED_RUN_ID);
    }

    #[tokio::test]
    async fn runtime_persistence_rejects_the_reserved_legacy_run_id() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&tmp.path().join("session.sqlite"))
            .await
            .unwrap();
        AgentPlanData::create_schema(&pool).await.unwrap();
        let plan = AgentPlanData {
            session_id: "session-1".to_string(),
            run_id: crate::run_id::LEGACY_UNASSIGNED_RUN_ID.to_string(),
            version: 1,
            explanation: None,
            items: Vec::new(),
            updated_at: Utc::now(),
        };
        assert!(plan.upsert(&pool).await.is_err());
    }
}
