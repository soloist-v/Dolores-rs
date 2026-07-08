use crate::database::model::{ModelData, SessionData, row_to_model, row_to_session};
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

    pub async fn get_model(&self, pool: &SqlitePool) -> sqlx::Result<ModelData> {
        match self
            .current_model_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
        {
            Some(model_id) => {
                let row = sqlx::query(
                    r#"
                    SELECT id, provider_id, name, api_model, modalities_json,
                           is_default, max_retries, max_context_tokens, max_completion_tokens,
                           max_parallel_tool_calls, temperature
                    FROM models
                    WHERE id = ?
                    "#,
                )
                .bind(model_id)
                .fetch_one(pool)
                .await?;
                Ok(row_to_model(row))
            }
            None => ModelData::default_model(pool, self.model_idx())
                .await?
                .ok_or(sqlx::Error::RowNotFound),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::crud::open_sqlite_pool;
    use crate::database::model::{
        AgentKind, DefaultModelIdx, ModelData, ProviderData, SessionStatus, Table, WorkspaceKind,
    };
    use crate::model::ModelCapabilities;
    use chrono::Utc;
    use serde_json::Value;

    async fn test_pool(path: &std::path::Path) -> SqlitePool {
        let pool = open_sqlite_pool(&path.join("data.sqlite")).await.unwrap();
        ProviderData::create_schema(&pool).await.unwrap();
        ModelData::create_schema(&pool).await.unwrap();
        pool
    }

    async fn insert_provider(pool: &SqlitePool) {
        ProviderData {
            id: "provider-1".to_string(),
            name: "provider".to_string(),
            base_url: "https://example.com".to_string(),
            key: "key".to_string(),
        }
        .upsert(pool)
        .await
        .unwrap();
    }

    fn model(id: &str, default_idx: Option<DefaultModelIdx>) -> ModelData {
        let mut model = ModelData {
            id: id.to_string(),
            provider_id: "provider-1".to_string(),
            name: id.to_string(),
            api_model: id.to_string(),
            capabilities: ModelCapabilities::default(),
            is_default: 0,
            max_retries: 3,
            max_context_tokens: None,
            max_completion_tokens: None,
            max_parallel_tool_calls: 1,
            temperature: 0.7,
        };
        if let Some(idx) = default_idx {
            model.set_default(idx, true);
        }
        model
    }

    fn session(current_model_id: Option<String>) -> SessionData {
        let now = Utc::now();
        SessionData {
            id: "session-1".to_string(),
            name: "session".to_string(),
            agent_kind: AgentKind::Main,
            parent_id: None,
            current_model_id,
            workspace_path: String::new(),
            workspace_kind: WorkspaceKind::Managed,
            session_dir: String::new(),
            status: SessionStatus::Ready,
            metadata: Value::Object(Default::default()),
            conversation_path: String::new(),
            created_at: now,
            updated_at: now,
        }
    }

    #[tokio::test]
    async fn get_model_uses_current_model_id_first() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        insert_provider(&pool).await;
        model("default", Some(DefaultModelIdx::Main))
            .upsert(&pool)
            .await
            .unwrap();
        model("explicit", None).upsert(&pool).await.unwrap();

        let loaded = session(Some("explicit".to_string()))
            .get_model(&pool)
            .await
            .unwrap();
        assert_eq!(loaded.id, "explicit");
    }

    #[tokio::test]
    async fn get_model_falls_back_to_kind_default() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        insert_provider(&pool).await;
        model("default", Some(DefaultModelIdx::Main))
            .upsert(&pool)
            .await
            .unwrap();

        let loaded = session(None).get_model(&pool).await.unwrap();
        assert_eq!(loaded.id, "default");
    }
}
