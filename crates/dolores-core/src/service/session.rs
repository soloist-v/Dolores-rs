use crate::database::model::{
    SessionData, SessionMcpServerRuleData, SessionRuleEffect as DatabaseRuleEffect,
    SessionToolRuleData,
};
use crate::service::session_resource::SESSION_RESOURCE_WILDCARD;
use anyhow::bail;
use sqlx::SqlitePool;

pub(crate) async fn insert_with_default_resource_rules(
    pool: &SqlitePool,
    session: &SessionData,
) -> anyhow::Result<()> {
    let mut transaction = pool.begin().await?;
    if SessionData::exists_in(&mut transaction, &session.id).await? {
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
    SessionToolRuleData {
        session_id: session.id.clone(),
        target_id: SESSION_RESOURCE_WILDCARD.to_string(),
        effect: DatabaseRuleEffect::Include,
    }
    .upsert_in(&mut transaction)
    .await?;
    transaction.commit().await?;
    Ok(())
}

pub(crate) async fn delete_with_resource_rules(
    pool: &SqlitePool,
    session_id: &str,
) -> anyhow::Result<()> {
    let mut transaction = pool.begin().await?;
    SessionMcpServerRuleData::delete_all_by_session_in(&mut transaction, session_id).await?;
    SessionToolRuleData::delete_all_by_session_in(&mut transaction, session_id).await?;
    SessionData::delete_in(&mut transaction, session_id).await?;
    transaction.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::model::{AgentKind, SessionStatus, Table, WorkspaceKind};
    use chrono::Utc;
    use sqlx::sqlite::SqlitePoolOptions;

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
    async fn new_session_and_default_rules_are_inserted_atomically_once() {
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
        let session = session("session-1");

        insert_with_default_resource_rules(&pool, &session)
            .await
            .unwrap();
        assert_eq!(
            SessionMcpServerRuleData::all_by_session(&pool, &session.id)
                .await
                .unwrap(),
            vec![SessionMcpServerRuleData {
                session_id: session.id.clone(),
                target_id: SESSION_RESOURCE_WILDCARD.into(),
                effect: DatabaseRuleEffect::Include,
            }]
        );
        assert_eq!(
            SessionToolRuleData::all_by_session(&pool, &session.id)
                .await
                .unwrap(),
            vec![SessionToolRuleData {
                session_id: session.id.clone(),
                target_id: SESSION_RESOURCE_WILDCARD.into(),
                effect: DatabaseRuleEffect::Include,
            }]
        );
        assert!(
            insert_with_default_resource_rules(&pool, &session)
                .await
                .is_err()
        );

        delete_with_resource_rules(&pool, &session.id)
            .await
            .unwrap();
        assert!(SessionData::find_by_id(&pool, &session.id).await.is_err());
        assert!(
            SessionMcpServerRuleData::all_by_session(&pool, &session.id)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            SessionToolRuleData::all_by_session(&pool, &session.id)
                .await
                .unwrap()
                .is_empty()
        );
    }
}
