use crate::database::model::{
    ProjectData, SessionData, SessionMcpServerRuleData, SessionRuleEffect as DatabaseRuleEffect,
};
use crate::domain::request::QuerySessionReq;
use crate::session::resource::SESSION_RESOURCE_WILDCARD;
use anyhow::bail;
use sqlx::SqlitePool;
use std::collections::{HashSet, VecDeque};

pub async fn insert_with_default_resource_rules(
    pool: &SqlitePool,
    session: &SessionData,
) -> anyhow::Result<()> {
    insert_with_default_resource_rules_and_project(pool, session, None).await
}

pub async fn insert_with_default_resource_rules_and_project(
    pool: &SqlitePool,
    session: &SessionData,
    project: Option<&ProjectData>,
) -> anyhow::Result<()> {
    insert_with_command(pool, session, project, None).await
}

pub async fn insert_with_command(
    pool: &SqlitePool,
    session: &SessionData,
    project: Option<&ProjectData>,
    command: Option<&super::SessionCreationCommand>,
) -> anyhow::Result<()> {
    sqlx::query("CREATE TABLE IF NOT EXISTS session_creation_commands(command_key TEXT PRIMARY KEY, fingerprint TEXT NOT NULL, session_id TEXT NOT NULL)").execute(pool).await?;
    let mut transaction = pool.begin().await?;
    if let Some(command) = command {
        sqlx::query("INSERT INTO session_creation_commands(command_key,fingerprint,session_id) VALUES(?,?,?) ON CONFLICT(command_key) DO NOTHING").bind(&command.key).bind(&command.fingerprint).bind(&session.id).execute(&mut *transaction).await?;
    }
    if let Some(project) = project {
        project.upsert_in(&mut transaction).await?;
    }
    if SessionData::exists_in(&mut transaction, &session.id).await? {
        if command.is_some() {
            transaction.commit().await?;
            return Ok(());
        }
        bail!("session already exists: {}", session.id);
    }
    session.upsert_in(&mut transaction).await?;
    SessionMcpServerRuleData {
        session_id: session.id.clone(),
        target_id: SESSION_RESOURCE_WILDCARD.to_string(),
        effect: DatabaseRuleEffect::Include,
    }
    .upsert_in(&mut transaction)
    .await?;
    transaction.commit().await?;
    Ok(())
}

pub async fn delete_sessions_with_resource_rules(
    pool: &SqlitePool,
    session_ids: &[String],
) -> anyhow::Result<()> {
    let mut transaction = pool.begin().await?;
    for session_id in session_ids {
        SessionMcpServerRuleData::delete_all_by_session_in(&mut transaction, session_id).await?;
        SessionData::delete_in(&mut transaction, session_id).await?;
    }
    transaction.commit().await?;
    Ok(())
}

pub async fn list_descendants_deepest_first(
    pool: &SqlitePool,
    session_id: &str,
) -> anyhow::Result<Vec<SessionData>> {
    let mut descendants = Vec::new();
    let mut pending = VecDeque::from([session_id.to_string()]);
    let mut seen = HashSet::from([session_id.to_string()]);

    while let Some(parent_id) = pending.pop_front() {
        let mut offset = 0;
        loop {
            let children = SessionData::query(
                pool,
                QuerySessionReq {
                    parent_id: Some(parent_id.clone()),
                    limit: Some(QuerySessionReq::MAX_LIMIT),
                    offset: Some(offset),
                    ..QuerySessionReq::default()
                },
            )
            .await?;
            let child_count = children.len();
            for child in children {
                if seen.insert(child.id.clone()) {
                    pending.push_back(child.id.clone());
                    descendants.push(child);
                }
            }
            if child_count < QuerySessionReq::MAX_LIMIT {
                break;
            }
            offset += child_count;
        }
    }
    descendants.reverse();
    Ok(descendants)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::crud::open_sqlite_pool;
    use crate::database::model::{
        AgentKind, DEFAULT_PROJECT_ID, SessionStatus, Table, WorkspaceKind,
    };

    fn session(id: &str) -> SessionData {
        let now = chrono::Utc::now();
        SessionData {
            id: id.to_string(),
            name: id.to_string(),
            agent_kind: AgentKind::Main,
            parent_id: None,
            current_model_id: None,
            project_id: DEFAULT_PROJECT_ID.to_string(),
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

    #[tokio::test]
    async fn project_draft_rolls_back_when_session_creation_fails() {
        let temp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&temp.path().join("data.sqlite"))
            .await
            .unwrap();
        SessionData::create_schema(&pool).await.unwrap();
        SessionMcpServerRuleData::create_schema(&pool)
            .await
            .unwrap();
        let duplicate = session("duplicate-session");
        insert_with_default_resource_rules(&pool, &duplicate)
            .await
            .unwrap();
        let now = chrono::Utc::now();
        let project = ProjectData {
            id: "draft-project".to_string(),
            name: "Draft".to_string(),
            root_path: Some("D:/Workspace/Draft".to_string()),
            extra_data: Default::default(),
            created_at: now,
            updated_at: now,
        };

        let error =
            insert_with_default_resource_rules_and_project(&pool, &duplicate, Some(&project))
                .await
                .expect_err("the duplicate session must abort the transaction");
        let project_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM projects WHERE id = ?")
            .bind(&project.id)
            .fetch_one(&pool)
            .await
            .unwrap();

        assert!(error.to_string().contains("session already exists"));
        assert_eq!(project_count, 0);
    }
}
