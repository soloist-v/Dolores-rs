use crate::database::model::{SessionData, row_to_session};
use crate::service::request::QuerySessionReq;
use sqlx::{AssertSqlSafe, SqlitePool};

// 主要实现CRUD (upsert 已合并进 database::model 的 Table::upsert 实现)
impl SessionData {
    /// Query sessions with optional filters and pagination.
    ///
    /// The query is composed dynamically so the SQL stays compact when
    /// no filters are set: every `WHERE` clause is appended only when
    /// the corresponding request field is `Some(_)`. Pagination is
    /// always clamped via `QuerySessionReq::effective_limit` /
    /// `effective_offset`, so a buggy or hostile caller can't dump the
    /// whole `sessions` table by requesting a million-row page.
    ///
    /// Ordering is `updated_at DESC, id ASC`: most-recently-active
    /// sessions first, with a stable tie-breaker so successive pages
    /// never skip or duplicate a row.
    ///
    /// The assembled SQL only mixes in literal column names — every
    /// user-supplied value flows through `bind`, never through string
    /// interpolation — so wrapping it in `AssertSqlSafe` is sound.
    pub(crate) async fn query(
        pool: &SqlitePool,
        cond: QuerySessionReq,
    ) -> anyhow::Result<Vec<SessionData>> {
        let mut sql = String::from(
            "SELECT id, name, agent_kind, parent_id, current_model_id, workspace_path, \
             workspace_kind, session_dir, status, metadata_json, conversation_path, \
             created_at, updated_at \
             FROM sessions",
        );
        let mut where_clauses: Vec<&str> = Vec::new();
        if cond.kind.is_some() {
            where_clauses.push("agent_kind = ?");
        }
        if cond.status.is_some() {
            where_clauses.push("status = ?");
        }
        if !where_clauses.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&where_clauses.join(" AND "));
        }
        sql.push_str(" ORDER BY updated_at DESC, id ASC LIMIT ? OFFSET ?");

        let limit = cond.effective_limit();
        let offset = cond.effective_offset();

        let mut query = sqlx::query(AssertSqlSafe(sql));
        if let Some(kind) = cond.kind {
            query = query.bind(kind.as_ref());
        }
        if let Some(status) = cond.status {
            query = query.bind(status.as_ref());
        }
        let rows = query
            .bind(limit as i64)
            .bind(offset as i64)
            .fetch_all(pool)
            .await?;
        rows.into_iter().map(row_to_session).collect()
    }
}
