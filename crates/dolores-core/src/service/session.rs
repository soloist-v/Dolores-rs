use crate::database::model::{
    SessionData, SessionMcpServerRuleData, SessionRuleEffect as DatabaseRuleEffect,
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
    descendants.reverse();
    Ok(descendants)
}
