use crate::database::model::{
    SessionMcpServerRuleData, row_to_mcp_server_rule, validate_session_rule,
};
use sqlx::{SqliteConnection, SqlitePool};

impl SessionMcpServerRuleData {
    pub(crate) async fn find_by_target(
        pool: &SqlitePool,
        session_id: &str,
        target_id: &str,
    ) -> anyhow::Result<Self> {
        let row = sqlx::query(
            "SELECT session_id, target_id, effect FROM session_mcp_server_rules \
             WHERE session_id = ? AND target_id = ?",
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
            "SELECT session_id, target_id, effect FROM session_mcp_server_rules \
             WHERE session_id = ? ORDER BY CASE WHEN target_id = '*' THEN 0 ELSE 1 END, target_id",
        )
        .bind(session_id)
        .fetch_all(pool)
        .await?;
        rows.into_iter().map(row_to_mcp_server_rule).collect()
    }

    pub(crate) async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        validate_session_rule(&self.session_id, &self.target_id, self.effect)?;
        sqlx::query(
            "INSERT INTO session_mcp_server_rules (session_id, target_id, effect) VALUES (?, ?, ?) \
             ON CONFLICT(session_id, target_id) DO UPDATE SET effect = excluded.effect",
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
            "INSERT INTO session_mcp_server_rules (session_id, target_id, effect) VALUES (?, ?, ?) \
             ON CONFLICT(session_id, target_id) DO UPDATE SET effect = excluded.effect",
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
