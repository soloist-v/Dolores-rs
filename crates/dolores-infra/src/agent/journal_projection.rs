//! Durable outbox consumer. Product projections and lossy observers are outside
//! the kernel and cannot cause a model/tool operation to be retried.
use crate::{
    agent::AgentRunState,
    events::notify::{ServiceNotification, service_notify},
};
use dolores_core::agent::{journal::*, *};
use sqlx::{Row, SqlitePool};
use std::sync::Arc;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

pub(super) fn publish(session: &str, generation: &str, receipt: &CommitReceipt) {
    service_notify(ServiceNotification::conversation_committed(
        session,
        generation,
        receipt.sequence as i64,
    ));
    for fact in &receipt.facts {
        let scope = match fact {
            Fact::Control { scope_id, .. } => Some(scope_id.as_str()),
            Fact::InputAccepted { receipt, .. } => match &receipt.origin {
                InputOrigin::Agent { scope_id, .. }
                | InputOrigin::Delegation { scope_id, .. }
                | InputOrigin::RuntimeNotice { scope_id, .. } => Some(scope_id.as_str()),
                _ => None,
            },
            _ => None,
        };
        if let Some(scope_id) = scope {
            service_notify(ServiceNotification::DataChanged(
                crate::events::event::DataChangedEvent::AgentDirectory {
                    scope_id: scope_id.into(),
                },
            ));
        }
        if matches!(fact, Fact::WorkSettled { .. }) {
            service_notify(ServiceNotification::conversation_delta_changed(session));
        }
        if matches!(fact, Fact::InputAccepted { .. } | Fact::RunFinished { .. }) {
            service_notify(ServiceNotification::agent_input_request_changed(
                session, "",
            ));
        }
        let state = match fact {
            Fact::RunQueued { run_id } => Some((run_id, AgentRunState::Running)),
            Fact::StopRecorded { run_id, intent } => Some((
                run_id,
                if matches!(intent, EndIntent::Interrupted(_)) {
                    AgentRunState::Stopping
                } else {
                    AgentRunState::Finalizing
                },
            )),
            Fact::RunFinished { outcome } => {
                if let Err(error) = super::execution::outcome_result(outcome.clone()) {
                    service_notify(ServiceNotification::agent_run_err(session, error));
                }
                Some((
                    &outcome.run_id,
                    match outcome.resolution() {
                        EndIntent::Completed => AgentRunState::Completed,
                        EndIntent::Interrupted(_) => AgentRunState::Interrupted,
                        EndIntent::Limited(_) => AgentRunState::Limited,
                        _ => AgentRunState::Failed,
                    },
                ))
            }
            _ => None,
        };
        if let Some((run, state)) = state {
            service_notify(ServiceNotification::agent_run_state(session, run, state));
        }
    }
}

/// Rebuild the small global projection from authoritative session facts. The
/// watermark and product summary commit together in the global database.
pub(super) async fn project(
    pool: &SqlitePool,
    global: &SqlitePool,
    session: &str,
    through: i64,
) -> anyhow::Result<()> {
    let mut read = pool.begin().await?;
    let generation: String =
        sqlx::query_scalar("SELECT store_generation FROM session_meta WHERE singleton=1")
            .fetch_one(&mut *read)
            .await?;
    let usage:Option<String>=sqlx::query_scalar("SELECT d.usage_json FROM model_message_data d JOIN messages m ON m.message_id=d.message_id WHERE d.usage_json IS NOT NULL AND m.commit_seq<=? ORDER BY m.seq DESC LIMIT 1").bind(through).fetch_optional(&mut *read).await?;
    read.commit().await?;
    let mut tx = global.begin().await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS conversation_projection(session_id TEXT PRIMARY KEY,generation TEXT NOT NULL,commit_seq INTEGER NOT NULL)").execute(&mut *tx).await?;
    let previous: Option<(String, i64)> = sqlx::query_as(
        "SELECT generation,commit_seq FROM conversation_projection WHERE session_id=?",
    )
    .bind(session)
    .fetch_optional(&mut *tx)
    .await?;
    if previous.is_some_and(|(g, seq)| g == generation && seq >= through) {
        return Ok(());
    }
    let changed = sqlx::query("UPDATE sessions SET latest_usage_json=? WHERE id=?")
        .bind(usage)
        .bind(session)
        .execute(&mut *tx)
        .await?;
    anyhow::ensure!(
        changed.rows_affected() == 1,
        "session route missing while projecting {session}"
    );
    sqlx::query("INSERT INTO conversation_projection VALUES(?,?,?) ON CONFLICT(session_id) DO UPDATE SET generation=excluded.generation,commit_seq=excluded.commit_seq").bind(session).bind(generation).bind(through).execute(&mut *tx).await?;
    tx.commit().await?;
    service_notify(ServiceNotification::session_changed(session));
    Ok(())
}

pub(super) async fn project_configuration(
    pool: &SqlitePool,
    global: &SqlitePool,
    session: &str,
) -> anyhow::Result<()> {
    let revisions: Vec<i64> = sqlx::query_scalar(
        "SELECT revision FROM configuration_outbox WHERE delivered=0 ORDER BY revision",
    )
    .fetch_all(pool)
    .await?;
    if let Some(config) = crate::storage::conversation::configuration::get(pool).await? {
        let params = serde_json::to_string(&config.execution.model_parameters)?;
        let changed=sqlx::query("UPDATE sessions SET project_id=?,workspace_path=?,workspace_kind=?,current_model_id=?,metadata_json=json_set(metadata_json,'$.model_additional_params',json(?)) WHERE id=? AND (project_id IS NOT ? OR workspace_path IS NOT ? OR workspace_kind IS NOT ? OR current_model_id IS NOT ? OR COALESCE(json_extract(metadata_json,'$.model_additional_params'),'{}')<>json(?))")
                       .bind(&config.binding.project_id).bind(&config.binding.workspace.canonical_path).bind(&config.binding.workspace.kind).bind(&config.execution.model_id).bind(&params).bind(session)
                       .bind(&config.binding.project_id).bind(&config.binding.workspace.canonical_path).bind(&config.binding.workspace.kind).bind(&config.execution.model_id).bind(&params).execute(global).await?;
        if changed.rows_affected() > 0 || !revisions.is_empty() {
            service_notify(ServiceNotification::session_changed(session));
        }
    }
    if !revisions.is_empty() {
        service_notify(ServiceNotification::session_changed(session));
        sqlx::query("UPDATE configuration_outbox SET delivered=1 WHERE revision<=?")
            .bind(revisions.last())
            .execute(pool)
            .await?;
    }
    Ok(())
}

pub(super) async fn consume(
    pool: SqlitePool,
    usage: Option<SqlitePool>,
    session: String,
    wake: Arc<Notify>,
    stop: CancellationToken,
) {
    loop {
        let notified = wake.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let batch = async {
            let generation: String = sqlx::query_scalar("SELECT store_generation FROM session_meta WHERE singleton=1").fetch_one(&pool).await?;
            if let Some(global)=usage.as_ref(){
                // A restored global database can lag a local delivered marker.
                // Rebuild to the authoritative local watermark even with no
                // pending outbox rows; no model or tool work is replayed.
                let latest:i64=sqlx::query_scalar("SELECT last_commit_seq FROM session_meta WHERE singleton=1").fetch_one(&pool).await?;
                project(&pool,global,&session,latest).await?;
            }
            if let Some(global)=usage.as_ref(){project_configuration(&pool,global,&session).await?;}
            let rows = sqlx::query("SELECT c.commit_seq,c.facts_json FROM commits c JOIN outbox o ON o.commit_seq=c.commit_seq WHERE o.delivered=0 ORDER BY c.commit_seq LIMIT 64").fetch_all(&pool).await?;
            let count = rows.len();
            for row in rows {
                let sequence: i64 = row.get(0);
                let facts = crate::storage::conversation::facts::unpack(&pool,serde_json::from_str(row.get::<&str,_>(1))?).await?;
                // Only the outbox operation is retried; external work is never replayed.
                if let Some(global)=usage.as_ref(){project(&pool,global,&session,sequence).await?;}
                publish(&session, &generation, &CommitReceipt { sequence: sequence as u64, facts });
                sqlx::query("UPDATE outbox SET delivered=1 WHERE commit_seq=?").bind(sequence).execute(&pool).await?;
            }
            Ok::<_, anyhow::Error>(count)
        }.await;
        match batch {
            Ok(64) => continue,
            Ok(_) if stop.is_cancelled() => return,
            Ok(_) => {
                tokio::select! { _ = notified => {}, _ = tokio::time::sleep(std::time::Duration::from_millis(500))=>{}, _ = stop.cancelled() => return }
            }
            Err(_) if stop.is_cancelled() => return,
            Err(error) => {
                crate::warn!("agent outbox projection pending for {session}: {error:#}");
                tokio::select! { _ = tokio::time::sleep(std::time::Duration::from_millis(250)) => {}, _ = stop.cancelled() => return }
            }
        }
    }
}
