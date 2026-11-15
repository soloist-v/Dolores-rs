use crate::database::model::{ModelData, SessionData, row_to_model, row_to_session};
use crate::domain::request::QuerySessionReq;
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
    pub async fn query(
        pool: &SqlitePool,
        cond: QuerySessionReq,
    ) -> anyhow::Result<Vec<SessionData>> {
        let mut sql = String::from(
            "SELECT id, name, agent_kind, parent_id, current_model_id, project_id, workspace_path, \
             workspace_kind, session_dir, status, metadata_json, conversation_path, \
             latest_usage_json, created_at, updated_at \
             FROM sessions",
        );
        let mut where_clauses: Vec<String> = vec![
            "id NOT IN (SELECT session_id FROM session_creation_intents WHERE phase<>'ready')"
                .into(),
        ];
        if cond.kind.is_some() {
            where_clauses.push("agent_kind = ?".to_string());
        }
        if cond.status.is_some() {
            where_clauses.push("status = ?".to_string());
        }
        let parent_id = cond
            .parent_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if parent_id.is_some() {
            where_clauses.push("parent_id = ?".to_string());
        }
        let project_id = cond
            .project_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if project_id.is_some() {
            where_clauses.push("project_id = ?".to_string());
        }
        let search_query = cond
            .query
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(escape_like_pattern);
        if search_query.is_some() {
            where_clauses.push(
                "(name LIKE ? ESCAPE '\\' OR workspace_path LIKE ? ESCAPE '\\' OR id LIKE ? ESCAPE '\\')"
                    .to_string(),
            );
        }
        let exclude_ids = cond
            .exclude_ids
            .iter()
            .map(|id| id.trim())
            .filter(|id| !id.is_empty())
            .take(64)
            .collect::<Vec<_>>();
        if !exclude_ids.is_empty() {
            where_clauses.push(format!(
                "id NOT IN ({})",
                std::iter::repeat_n("?", exclude_ids.len())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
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
        if let Some(parent_id) = parent_id {
            query = query.bind(parent_id);
        }
        if let Some(project_id) = project_id {
            query = query.bind(project_id);
        }
        if let Some(search_query) = search_query {
            let pattern = format!("%{search_query}%");
            query = query
                .bind(pattern.clone())
                .bind(pattern.clone())
                .bind(pattern);
        }
        for id in exclude_ids {
            query = query.bind(id);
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
                    SELECT id, provider_id, name, api_model, api_protocol, modalities_json,
                           is_default, max_retries, max_context_tokens, max_completion_tokens,
                           max_parallel_tool_calls, temperature, additional_params_schema_json,
                           default_additional_params_json
                    FROM models
                    WHERE id = ?
                    "#,
                )
                .bind(model_id)
                .fetch_one(pool)
                .await?;
                Ok(row_to_model(row))
            }
            None => ModelData::default_model(pool)
                .await?
                .ok_or(sqlx::Error::RowNotFound),
        }
    }
}

fn escape_like_pattern(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::crud::open_sqlite_pool;
    use crate::database::model::{
        AgentKind, ModelData, ProjectData, ProviderData, SessionStatus, Table, WorkspaceKind,
    };
    use crate::model::ModelCapabilities;
    use chrono::{Duration, Utc};

    async fn test_pool(path: &std::path::Path) -> SqlitePool {
        let pool = open_sqlite_pool(&path.join("data.sqlite")).await.unwrap();
        SessionData::create_schema(&pool).await.unwrap();
        ProviderData::create_schema(&pool).await.unwrap();
        ModelData::create_schema(&pool).await.unwrap();
        pool
    }

    async fn insert_provider(pool: &SqlitePool) {
        ProviderData {
            id: "provider-1".to_string(),
            name: "provider".to_string(),
            icon_data: Vec::new(),
            icon_media_type: String::new(),
            base_url: "https://example.com".to_string(),
            key: "key".to_string(),
            api_protocol: crate::model::ApiProtocol::AnthropicMessages,
        }
        .upsert(pool)
        .await
        .unwrap();
    }

    fn model(id: &str, is_default: bool) -> ModelData {
        ModelData {
            id: id.to_string(),
            provider_id: "provider-1".to_string(),
            name: id.to_string(),
            api_model: id.to_string(),
            api_protocol: crate::model::ApiProtocol::AnthropicMessages,
            capabilities: ModelCapabilities::default(),
            is_default,
            max_retries: 3,
            max_context_tokens: None,
            max_completion_tokens: None,
            max_parallel_tool_calls: 1,
            temperature: 0.7,
            additional_params_schema: serde_json::json!({}),
            default_additional_params: serde_json::json!({}),
        }
    }

    fn session(current_model_id: Option<String>) -> SessionData {
        let now = Utc::now();
        SessionData {
            id: "session-1".to_string(),
            name: "session".to_string(),
            agent_kind: AgentKind::Main,
            parent_id: None,
            current_model_id,
            project_id: crate::database::model::DEFAULT_PROJECT_ID.to_string(),
            workspace_path: String::new(),
            workspace_kind: WorkspaceKind::Managed,
            session_dir: String::new(),
            status: SessionStatus::Ready,
            extra_data: Default::default(),
            conversation_path: String::new(),
            latest_usage_json: None,
            created_at: now,
            updated_at: now,
        }
    }

    fn query_session(id: &str, name: &str, workspace: &str, updated_seconds: i64) -> SessionData {
        let created_at = Utc::now();
        SessionData {
            id: id.to_string(),
            name: name.to_string(),
            agent_kind: AgentKind::Main,
            parent_id: None,
            current_model_id: None,
            project_id: crate::database::model::DEFAULT_PROJECT_ID.to_string(),
            workspace_path: workspace.to_string(),
            workspace_kind: WorkspaceKind::Managed,
            session_dir: String::new(),
            status: SessionStatus::Ready,
            extra_data: Default::default(),
            conversation_path: String::new(),
            latest_usage_json: None,
            created_at,
            updated_at: created_at + Duration::seconds(updated_seconds),
        }
    }

    #[tokio::test]
    async fn get_model_uses_current_model_id_first() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        insert_provider(&pool).await;
        model("default", true).upsert(&pool).await.unwrap();
        model("explicit", false).upsert(&pool).await.unwrap();

        let loaded = session(Some("explicit".to_string()))
            .get_model(&pool)
            .await
            .unwrap();
        assert_eq!(loaded.id, "explicit");
        assert_eq!(
            loaded.api_protocol,
            crate::model::ApiProtocol::AnthropicMessages
        );
    }

    #[tokio::test]
    async fn get_model_falls_back_to_global_default() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        insert_provider(&pool).await;
        model("default", true).upsert(&pool).await.unwrap();

        let loaded = session(None).get_model(&pool).await.unwrap();
        assert_eq!(loaded.id, "default");
        assert_eq!(
            loaded.api_protocol,
            crate::model::ApiProtocol::AnthropicMessages
        );
    }

    #[tokio::test]
    async fn query_searches_session_fields_and_escapes_like_wildcards() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        for row in [
            query_session("alpha-id", "Planning notes", "D:/work/alpha", 1),
            query_session("needle-id", "Ordinary title", "D:/work/beta", 2),
            query_session("workspace-id", "Other notes", "D:/work/needle", 3),
            query_session("percent-id", "Review 100% complete", "D:/work/gamma", 4),
        ] {
            row.upsert(&pool).await.unwrap();
        }

        let matches = SessionData::query(
            &pool,
            QuerySessionReq {
                query: Some("needle".to_string()),
                ..QuerySessionReq::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            matches
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            vec!["workspace-id", "needle-id"]
        );

        let literal_percent = SessionData::query(
            &pool,
            QuerySessionReq {
                query: Some("%".to_string()),
                ..QuerySessionReq::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(literal_percent.len(), 1);
        assert_eq!(literal_percent[0].id, "percent-id");
    }

    #[tokio::test]
    async fn query_applies_exclusions_before_stable_pagination() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        for (index, id) in ["session-a", "session-b", "session-c", "session-d"]
            .into_iter()
            .enumerate()
        {
            query_session(id, id, "D:/work", index as i64)
                .upsert(&pool)
                .await
                .unwrap();
        }

        let matches = SessionData::query(
            &pool,
            QuerySessionReq {
                exclude_ids: vec!["session-c".to_string()],
                limit: Some(1),
                offset: Some(1),
                ..QuerySessionReq::default()
            },
        )
        .await
        .unwrap();

        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].id, "session-b");
    }

    #[tokio::test]
    async fn query_filters_direct_children_by_parent_id() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let mut child_a = query_session("child-a", "Child A", "D:/work", 1);
        child_a.parent_id = Some("parent-a".to_string());
        let mut child_b = query_session("child-b", "Child B", "D:/work", 2);
        child_b.parent_id = Some("parent-b".to_string());
        child_a.upsert(&pool).await.unwrap();
        child_b.upsert(&pool).await.unwrap();

        let matches = SessionData::query(
            &pool,
            QuerySessionReq {
                parent_id: Some("parent-a".to_string()),
                ..QuerySessionReq::default()
            },
        )
        .await
        .unwrap();

        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].id, "child-a");
    }

    #[tokio::test]
    async fn query_filters_sessions_by_explicit_project_relationship() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let now = Utc::now();
        for id in ["project-a", "project-b"] {
            ProjectData {
                id: id.to_string(),
                name: id.to_string(),
                root_path: None,
                extra_data: Default::default(),
                created_at: now,
                updated_at: now,
            }
            .upsert(&pool)
            .await
            .unwrap();
        }
        let mut session_a = query_session("session-a", "Session A", "D:/worktree-a", 1);
        session_a.project_id = "project-a".to_string();
        let mut session_b = query_session("session-b", "Session B", "D:/worktree-b", 2);
        session_b.project_id = "project-b".to_string();
        session_a.upsert(&pool).await.unwrap();
        session_b.upsert(&pool).await.unwrap();

        let matches = SessionData::query(
            &pool,
            QuerySessionReq {
                project_id: Some("project-a".to_string()),
                ..QuerySessionReq::default()
            },
        )
        .await
        .unwrap();

        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].id, "session-a");
        assert_eq!(matches[0].workspace_path, "D:/worktree-a");
    }

    #[tokio::test]
    async fn default_project_query_returns_default_project_sessions() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let session = query_session("legacy-session", "Legacy", "D:/legacy", 1);
        session.upsert(&pool).await.unwrap();

        let matches = SessionData::query(
            &pool,
            QuerySessionReq {
                project_id: Some(crate::database::model::DEFAULT_PROJECT_ID.to_string()),
                ..QuerySessionReq::default()
            },
        )
        .await
        .unwrap();

        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].id, "legacy-session");
        assert_eq!(
            matches[0].project_id,
            crate::database::model::DEFAULT_PROJECT_ID
        );
    }
}
