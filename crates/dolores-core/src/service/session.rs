use crate::database::model::{
    SessionData, SessionMcpServerRuleData, SessionRuleEffect as DatabaseRuleEffect,
    SessionToolRuleData,
};
use crate::service::request::QuerySessionReq;
use crate::service::session_resource::SESSION_RESOURCE_WILDCARD;
use anyhow::bail;
use sqlx::SqlitePool;
use std::collections::{HashSet, VecDeque};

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

pub(crate) async fn delete_sessions_with_resource_rules(
    pool: &SqlitePool,
    session_ids: &[String],
) -> anyhow::Result<()> {
    let mut transaction = pool.begin().await?;
    for session_id in session_ids {
        SessionMcpServerRuleData::delete_all_by_session_in(&mut transaction, session_id).await?;
        SessionToolRuleData::delete_all_by_session_in(&mut transaction, session_id).await?;
        SessionData::delete_in(&mut transaction, session_id).await?;
    }
    transaction.commit().await?;
    Ok(())
}

pub(crate) async fn list_descendants_deepest_first(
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

    // Breadth-first discovery followed by reversal guarantees descendants
    // are removed before their parents, including nested sub/recovery runs.
    descendants.reverse();
    Ok(descendants)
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

        delete_sessions_with_resource_rules(&pool, std::slice::from_ref(&session.id))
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

    #[tokio::test]
    async fn descendant_tree_and_resource_rules_are_deleted_together() {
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

        let parent = session("parent");
        let mut child = session("child");
        child.agent_kind = AgentKind::Sub;
        child.parent_id = Some(parent.id.clone());
        let mut grandchild = session("grandchild");
        grandchild.agent_kind = AgentKind::Sub;
        grandchild.parent_id = Some(child.id.clone());
        for row in [&parent, &child, &grandchild] {
            insert_with_default_resource_rules(&pool, row)
                .await
                .unwrap();
        }

        let descendants = list_descendants_deepest_first(&pool, &parent.id)
            .await
            .unwrap();
        assert_eq!(
            descendants
                .iter()
                .map(|session| session.id.as_str())
                .collect::<Vec<_>>(),
            vec!["grandchild", "child"]
        );

        let mut session_ids = descendants
            .iter()
            .map(|session| session.id.clone())
            .collect::<Vec<_>>();
        session_ids.push(parent.id.clone());
        delete_sessions_with_resource_rules(&pool, &session_ids)
            .await
            .unwrap();

        for session_id in session_ids {
            assert!(SessionData::find_by_id(&pool, &session_id).await.is_err());
            assert!(
                SessionMcpServerRuleData::all_by_session(&pool, &session_id)
                    .await
                    .unwrap()
                    .is_empty()
            );
            assert!(
                SessionToolRuleData::all_by_session(&pool, &session_id)
                    .await
                    .unwrap()
                    .is_empty()
            );
        }
    }
}
