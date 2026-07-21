use crate::database::model::{
    SessionMcpServerRuleData, SessionToolRuleData, row_to_mcp_server_rule, row_to_tool_rule,
    validate_session_rule,
};
use sqlx::{SqliteConnection, SqlitePool};

impl SessionMcpServerRuleData {
    pub(crate) async fn find_by_target(
        pool: &SqlitePool,
        session_id: &str,
        target_id: &str,
    ) -> anyhow::Result<Self> {
        let row = sqlx::query(
            r#"
            SELECT session_id, target_id, effect
            FROM session_mcp_server_rules
            WHERE session_id = ? AND target_id = ?
            "#,
        )
        .bind(session_id)
        .bind(target_id.trim())
        .fetch_one(pool)
        .await?;
        row_to_mcp_server_rule(row)
    }

    pub(crate) async fn all_by_session(
        pool: &SqlitePool,
        session_id: &str,
    ) -> anyhow::Result<Vec<Self>> {
        let rows = sqlx::query(
            r#"
            SELECT session_id, target_id, effect
            FROM session_mcp_server_rules
            WHERE session_id = ?
            ORDER BY CASE WHEN target_id = '*' THEN 0 ELSE 1 END, target_id
            "#,
        )
        .bind(session_id)
        .fetch_all(pool)
        .await?;
        rows.into_iter().map(row_to_mcp_server_rule).collect()
    }

    pub(crate) async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        validate_session_rule(&self.session_id, &self.target_id, self.effect)?;
        sqlx::query(
            r#"
            INSERT INTO session_mcp_server_rules (session_id, target_id, effect)
            VALUES (?, ?, ?)
            ON CONFLICT(session_id, target_id) DO UPDATE SET effect = excluded.effect
            "#,
        )
        .bind(&self.session_id)
        .bind(self.target_id.trim())
        .bind(self.effect.as_str())
        .execute(pool)
        .await?;
        Ok(())
    }

    pub(crate) async fn upsert_in(&self, connection: &mut SqliteConnection) -> anyhow::Result<()> {
        validate_session_rule(&self.session_id, &self.target_id, self.effect)?;
        sqlx::query(
            r#"
            INSERT INTO session_mcp_server_rules (session_id, target_id, effect)
            VALUES (?, ?, ?)
            ON CONFLICT(session_id, target_id) DO UPDATE SET effect = excluded.effect
            "#,
        )
        .bind(&self.session_id)
        .bind(self.target_id.trim())
        .bind(self.effect.as_str())
        .execute(connection)
        .await?;
        Ok(())
    }

    pub(crate) async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        validate_session_rule(&self.session_id, &self.target_id, self.effect)?;
        sqlx::query("DELETE FROM session_mcp_server_rules WHERE session_id = ? AND target_id = ?")
            .bind(&self.session_id)
            .bind(self.target_id.trim())
            .execute(pool)
            .await?;
        Ok(())
    }

    pub(crate) async fn delete_all_by_session_in(
        connection: &mut SqliteConnection,
        session_id: &str,
    ) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM session_mcp_server_rules WHERE session_id = ?")
            .bind(session_id)
            .execute(connection)
            .await?;
        Ok(())
    }
}

impl SessionToolRuleData {
    pub(crate) async fn find_by_target(
        pool: &SqlitePool,
        session_id: &str,
        target_id: &str,
    ) -> anyhow::Result<Self> {
        let row = sqlx::query(
            r#"
            SELECT session_id, target_id, effect
            FROM session_tool_rules
            WHERE session_id = ? AND target_id = ?
            "#,
        )
        .bind(session_id)
        .bind(target_id.trim())
        .fetch_one(pool)
        .await?;
        row_to_tool_rule(row)
    }

    pub(crate) async fn all_by_session(
        pool: &SqlitePool,
        session_id: &str,
    ) -> anyhow::Result<Vec<Self>> {
        let rows = sqlx::query(
            r#"
            SELECT session_id, target_id, effect
            FROM session_tool_rules
            WHERE session_id = ?
            ORDER BY CASE WHEN target_id = '*' THEN 0 ELSE 1 END, target_id
            "#,
        )
        .bind(session_id)
        .fetch_all(pool)
        .await?;
        rows.into_iter().map(row_to_tool_rule).collect()
    }

    pub(crate) async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        validate_session_rule(&self.session_id, &self.target_id, self.effect)?;
        sqlx::query(
            r#"
            INSERT INTO session_tool_rules (session_id, target_id, effect)
            VALUES (?, ?, ?)
            ON CONFLICT(session_id, target_id) DO UPDATE SET effect = excluded.effect
            "#,
        )
        .bind(&self.session_id)
        .bind(self.target_id.trim())
        .bind(self.effect.as_str())
        .execute(pool)
        .await?;
        Ok(())
    }

    pub(crate) async fn upsert_in(&self, connection: &mut SqliteConnection) -> anyhow::Result<()> {
        validate_session_rule(&self.session_id, &self.target_id, self.effect)?;
        sqlx::query(
            r#"
            INSERT INTO session_tool_rules (session_id, target_id, effect)
            VALUES (?, ?, ?)
            ON CONFLICT(session_id, target_id) DO UPDATE SET effect = excluded.effect
            "#,
        )
        .bind(&self.session_id)
        .bind(self.target_id.trim())
        .bind(self.effect.as_str())
        .execute(connection)
        .await?;
        Ok(())
    }

    pub(crate) async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        validate_session_rule(&self.session_id, &self.target_id, self.effect)?;
        sqlx::query("DELETE FROM session_tool_rules WHERE session_id = ? AND target_id = ?")
            .bind(&self.session_id)
            .bind(self.target_id.trim())
            .execute(pool)
            .await?;
        Ok(())
    }

    pub(crate) async fn delete_all_by_session_in(
        connection: &mut SqliteConnection,
        session_id: &str,
    ) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM session_tool_rules WHERE session_id = ?")
            .bind(session_id)
            .execute(connection)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::model::{
        AgentKind, SessionData, SessionRuleEffect, SessionStatus, Table, WorkspaceKind,
    };
    use chrono::Utc;
    use sqlx::sqlite::SqlitePoolOptions;

    async fn test_pool() -> SqlitePool {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::query("PRAGMA foreign_keys = ON")
            .execute(&pool)
            .await
            .unwrap();
        SessionData::create_schema(&pool).await.unwrap();
        SessionMcpServerRuleData::create_schema(&pool)
            .await
            .unwrap();
        SessionToolRuleData::create_schema(&pool).await.unwrap();
        pool
    }

    fn session(id: &str) -> SessionData {
        let now = Utc::now();
        SessionData {
            id: id.to_string(),
            name: "session".into(),
            agent_kind: AgentKind::Main,
            parent_id: None,
            current_model_id: None,
            workspace_path: String::new(),
            workspace_kind: WorkspaceKind::Managed,
            session_dir: String::new(),
            status: SessionStatus::Ready,
            metadata: serde_json::json!({}),
            conversation_path: String::new(),
            created_at: now,
            updated_at: now,
        }
    }

    #[tokio::test]
    async fn explicit_rule_models_round_trip_without_replacing_other_rows() {
        let pool = test_pool().await;
        let session = session("session-1");
        session.upsert(&pool).await.unwrap();

        SessionMcpServerRuleData {
            session_id: session.id.clone(),
            target_id: "*".into(),
            effect: SessionRuleEffect::Include,
        }
        .upsert(&pool)
        .await
        .unwrap();
        SessionToolRuleData {
            session_id: session.id.clone(),
            target_id: "*".into(),
            effect: SessionRuleEffect::Include,
        }
        .upsert(&pool)
        .await
        .unwrap();

        let seeded_mcp = SessionMcpServerRuleData::all_by_session(&pool, &session.id)
            .await
            .unwrap();
        let seeded_tools = SessionToolRuleData::all_by_session(&pool, &session.id)
            .await
            .unwrap();
        assert_eq!(seeded_mcp.len(), 1);
        assert_eq!(seeded_tools.len(), 1);
        assert_eq!(seeded_mcp[0].target_id, "*");
        assert_eq!(seeded_tools[0].target_id, "*");

        let mut rule = SessionMcpServerRuleData {
            session_id: session.id.clone(),
            target_id: "browser".into(),
            effect: SessionRuleEffect::Exclude,
        };
        rule.upsert(&pool).await.unwrap();
        let rows = SessionMcpServerRuleData::all_by_session(&pool, &session.id)
            .await
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].target_id, "*");
        assert_eq!(rows[1], rule);

        rule.effect = SessionRuleEffect::Include;
        rule.upsert(&pool).await.unwrap();
        assert_eq!(
            SessionMcpServerRuleData::find_by_target(&pool, &session.id, "browser")
                .await
                .unwrap(),
            rule
        );
        assert_eq!(
            SessionMcpServerRuleData::all_by_session(&pool, &session.id)
                .await
                .unwrap()
                .len(),
            2
        );

        rule.delete(&pool).await.unwrap();
        assert_eq!(
            SessionMcpServerRuleData::all_by_session(&pool, &session.id)
                .await
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn database_constraints_reject_invalid_rules_and_cascade_session_deletes() {
        let pool = test_pool().await;
        let session = session("session-2");
        session.upsert(&pool).await.unwrap();

        SessionMcpServerRuleData {
            session_id: session.id.clone(),
            target_id: "*".into(),
            effect: SessionRuleEffect::Include,
        }
        .upsert(&pool)
        .await
        .unwrap();
        SessionToolRuleData {
            session_id: session.id.clone(),
            target_id: "*".into(),
            effect: SessionRuleEffect::Include,
        }
        .upsert(&pool)
        .await
        .unwrap();

        let invalid_wildcard = SessionToolRuleData {
            session_id: session.id.clone(),
            target_id: "*".into(),
            effect: SessionRuleEffect::Exclude,
        };
        assert!(invalid_wildcard.upsert(&pool).await.is_err());
        assert!(
            sqlx::query(
                "INSERT INTO session_tool_rules (session_id, target_id, effect) VALUES (?, '*', 'exclude')",
            )
            .bind(&session.id)
            .execute(&pool)
            .await
            .is_err()
        );
        assert!(
            sqlx::query(
                "INSERT INTO session_tool_rules (session_id, target_id, effect) VALUES ('missing-session', 'tool', 'include')",
            )
            .execute(&pool)
            .await
            .is_err()
        );

        sqlx::query("DELETE FROM sessions WHERE id = ?")
            .bind(&session.id)
            .execute(&pool)
            .await
            .unwrap();
        let mcp_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM session_mcp_server_rules WHERE session_id = ?",
        )
        .bind(&session.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let tool_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM session_tool_rules WHERE session_id = ?")
                .bind(&session.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!((mcp_count, tool_count), (0, 0));
    }
}
