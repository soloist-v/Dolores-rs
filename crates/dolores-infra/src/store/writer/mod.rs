mod schema;
mod session;
pub(super) use schema::initialize;

use super::{
    Write, WriteOp,
    codec::{decode, encode},
    db_error,
    queries::*,
};
use dolores_core::{commit::*, identity::*};
use sqlx::{Row, SqliteConnection, SqlitePool};
use std::{
    collections::BTreeSet,
    fs::File,
    sync::{Arc, Mutex},
};
use tokio::sync::{mpsc, watch};

pub(super) async fn run(
    pool: SqlitePool,
    mut receiver: mpsc::Receiver<Write>,
    changed: watch::Sender<CommitSeq>,
    _ownership: Arc<Mutex<Option<File>>>,
) -> CommitResult<()> {
    while let Some(Write { op, reply }) = receiver.recv().await {
        if let WriteOp::CollectArtifacts {
            artifacts,
            grace,
            collected,
        } = op
        {
            // No later reference commit can pass this maintenance operation.
            // Cancellation of its caller does not drop its filesystem futures/locks.
            let result = async {
                let references: Vec<String> =
                    sqlx::query_scalar("SELECT DISTINCT hash FROM artifact_refs")
                        .fetch_all(&pool)
                        .await
                        .map_err(db_error)?;
                artifacts
                    .collect(&references.into_iter().collect(), grace)
                    .await
            }
            .await;
            let _ = collected.send(result);
            let receipt = super::queries::version(&pool)
                .await
                .map(|version| CommitReceipt {
                    version,
                    effect: CommitEffect::Maintenance,
                });
            let _ = reply.send(receipt);
            continue;
        }
        if matches!(op, WriteOp::Shutdown) {
            let version = super::queries::version(&pool).await?;
            let _ = reply.send(Ok(CommitReceipt {
                version,
                effect: CommitEffect::Maintenance,
            }));
            break;
        }
        let result = apply(&pool, op).await;
        if let Ok(receipt) = &result {
            changed.send_if_modified(|seq| {
                if *seq < receipt.version.seq {
                    *seq = receipt.version.seq;
                    true
                } else {
                    false
                }
            });
        }
        // Result delivery is optional. A disconnected command still committed.
        let _ = reply.send(result);
    }
    pool.close().await;
    Ok(())
}

async fn existing_receipt(
    connection: &mut SqliteConnection,
    command: &Command,
) -> CommitResult<Option<CommitReceipt>> {
    if command.principal.trim().is_empty() {
        return Err(CommitError::Invalid("empty command principal".into()));
    }
    let row = sqlx::query(
        "SELECT fingerprint, receipt FROM command_receipts WHERE principal = ? AND command_id = ?",
    )
    .bind(&command.principal)
    .bind(command.id.to_string())
    .fetch_optional(connection)
    .await
    .map_err(db_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    if row.try_get::<Vec<u8>, _>("fingerprint").map_err(db_error)? != command.fingerprint {
        return Err(CommitError::Conflict(
            "CommandId reused with different arguments".into(),
        ));
    }
    Ok(Some(decode(row.try_get("receipt").map_err(db_error)?)?))
}

async fn commit_receipt(
    connection: &mut SqliteConnection,
    keys: BTreeSet<Invalidation>,
    effect: CommitEffect,
    command: Option<&Command>,
) -> CommitResult<CommitReceipt> {
    let advanced = sqlx::query("UPDATE store_meta SET commit_seq = commit_seq + 1 WHERE singleton = 1 AND commit_seq < 9223372036854775807")
        .execute(&mut *connection)
        .await
        .map_err(db_error)?;
    if advanced.rows_affected() != 1 {
        return Err(CommitError::Corrupt(
            "commit sequence exhausted or metadata missing".into(),
        ));
    }
    let version = version_in(connection).await?;
    let receipt = CommitReceipt { version, effect };
    sqlx::query("INSERT INTO outbox(commit_seq, keys) VALUES (?, ?)")
        .bind(integer(version.seq.0)?)
        .bind(encode(&keys)?)
        .execute(&mut *connection)
        .await
        .map_err(db_error)?;
    if let Some(command) = command {
        sqlx::query("INSERT INTO command_receipts(principal, command_id, fingerprint, receipt) VALUES (?, ?, ?, ?)")
            .bind(&command.principal).bind(command.id.to_string()).bind(command.fingerprint.as_slice()).bind(encode(&receipt)?)
            .execute(connection).await.map_err(db_error)?;
    }
    Ok(receipt)
}

async fn apply(pool: &SqlitePool, op: WriteOp) -> CommitResult<CommitReceipt> {
    // A cancelled caller cannot release the actor permit while its commit is pending.
    let _held_permit = match &op {
        WriteOp::Session { permit, .. } | WriteOp::RetainArtifact { permit, .. } => {
            Some(permit.clone())
        }
        _ => None,
    };
    let mut tx = pool.begin().await.map_err(db_error)?;
    let command = match &op {
        WriteOp::Project(_, command) | WriteOp::CreateSession(_, command) => Some(command),
        WriteOp::Session { transaction, .. } => transaction.command.as_ref(),
        _ => None,
    };
    if let Some(command) = command {
        if let Some(receipt) = existing_receipt(&mut tx, command).await? {
            tx.commit().await.map_err(db_error)?;
            return Ok(receipt);
        }
    }
    let command = command.cloned();
    let mut keys = BTreeSet::new();
    let mut effect = CommitEffect::Maintenance;
    let mut terminal = None;
    match op {
        WriteOp::Project(project, _) => {
            if project.name.trim().is_empty() {
                return Err(CommitError::Invalid("empty project name".into()));
            }
            let workspace = project
                .workspace
                .as_ref()
                .map(|path| {
                    path.to_str()
                        .map(str::to_owned)
                        .ok_or_else(|| CommitError::Invalid("workspace must be valid UTF-8".into()))
                })
                .transpose()?;
            sqlx::query("INSERT INTO projects(id, name, workspace) VALUES (?, ?, ?)")
                .bind(project.id.to_string())
                .bind(project.name.trim())
                .bind(workspace)
                .execute(&mut *tx)
                .await
                .map_err(db_error)?;
            keys.extend([
                Invalidation::Projects,
                Invalidation::Project { id: project.id },
            ]);
            effect = CommitEffect::ProjectCreated { id: project.id };
        }
        WriteOp::CreateSession(session, _) => {
            effect = session::create(&mut tx, session, &mut keys).await?;
        }
        WriteOp::Session {
            permit,
            transaction,
        } => {
            effect = session::apply(&mut tx, permit.session, transaction, &mut keys).await?;
        }
        WriteOp::Dispatch(id) => {
            let work = work_in(&mut tx, id).await?;
            if work.phase != WorkPhase::Planned {
                return Err(CommitError::Conflict(
                    "work already dispatched or settled".into(),
                ));
            }
            sqlx::query("UPDATE invocations SET phase = 'dispatching' WHERE id = ?")
                .bind(id.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db_error)?;
            keys.insert(Invalidation::Invocation { id });
            effect = CommitEffect::WorkChanged { id };
        }
        WriteOp::Settle(id, outcome) => {
            let work = work_in(&mut tx, id).await?;
            if let Some(previous) = work.outcome {
                if encode(&previous)? != encode(&outcome)? {
                    return Err(CommitError::Conflict(
                        "invocation already has a different terminal result".into(),
                    ));
                }
                let receipt: String =
                    sqlx::query_scalar("SELECT terminal_receipt FROM invocations WHERE id = ?")
                        .bind(id.to_string())
                        .fetch_one(&mut *tx)
                        .await
                        .map_err(db_error)?;
                tx.commit().await.map_err(db_error)?;
                return decode(&receipt);
            }
            if work.phase == WorkPhase::Planned
                && !matches!(outcome, WorkOutcome::NotExecuted { .. })
            {
                return Err(CommitError::Conflict(
                    "I/O intent has not been committed".into(),
                ));
            }
            match (&work.spec, &outcome) {
                (WorkSpec::Model { .. }, WorkOutcome::Tool { .. })
                | (WorkSpec::Tool { .. }, WorkOutcome::Model { .. }) => {
                    return Err(CommitError::Invalid(
                        "result kind differs from invocation kind".into(),
                    ));
                }
                _ => {}
            }
            if let WorkOutcome::Tool {
                result,
                action: Some(action),
            } = &outcome
            {
                if !result.is_success() {
                    return Err(CommitError::Invalid(
                        "an unsuccessful tool cannot propose a context action".into(),
                    ));
                }
                let step = match &work.spec {
                    WorkSpec::Tool { step, .. } => *step,
                    _ => unreachable!(),
                };
                if action.run != work.run
                    || action.step != step
                    || action.branch != work.context.branch
                {
                    return Err(CommitError::Invalid(
                        "action provenance differs from its invocation".into(),
                    ));
                }
            }
            sqlx::query("UPDATE invocations SET phase = 'settled', outcome = ? WHERE id = ?")
                .bind(encode(&outcome)?)
                .bind(id.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db_error)?;
            terminal = Some(id);
            effect = CommitEffect::WorkChanged { id };
            keys.extend([
                Invalidation::Invocation { id },
                Invalidation::Timeline {
                    session: work.session,
                },
            ]);
        }
        WriteOp::RetainArtifact {
            permit,
            lease,
            media_type,
        } => {
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?)")
                    .bind(permit.session.to_string())
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(db_error)?;
            if !exists {
                return Err(CommitError::NotFound("artifact's session".into()));
            }
            sqlx::query("INSERT INTO artifacts(hash, size, media_type) VALUES (?, ?, ?) ON CONFLICT(hash) DO NOTHING")
                .bind(lease.hash()).bind(integer(lease.len())?).bind(media_type).execute(&mut *tx).await.map_err(db_error)?;
            sqlx::query("INSERT OR IGNORE INTO artifact_refs(session_id, hash) VALUES (?, ?)")
                .bind(permit.session.to_string())
                .bind(lease.hash())
                .execute(&mut *tx)
                .await
                .map_err(db_error)?;
            keys.insert(Invalidation::Timeline {
                session: permit.session,
            });
        }
        WriteOp::Recover(boot) => {
            let rows = sqlx::query("SELECT id, session_id FROM runs WHERE status = 'active' AND (boot_id IS NULL OR boot_id != ?)")
                .bind(boot.to_string()).fetch_all(&mut *tx).await.map_err(db_error)?;
            for row in rows {
                let id: RunId = parse_id(row.try_get("id").map_err(db_error)?)?;
                sqlx::query("UPDATE runs SET status = 'interrupted' WHERE id = ?")
                    .bind(id.to_string())
                    .execute(&mut *tx)
                    .await
                    .map_err(db_error)?;
                keys.extend([
                    Invalidation::Run { id },
                    Invalidation::Session {
                        id: parse_id(row.try_get("session_id").map_err(db_error)?)?,
                    },
                ]);
            }
            let rows = sqlx::query("SELECT i.id, i.session_id, i.phase FROM invocations i JOIN runs r ON r.id = i.run_id WHERE i.outcome IS NULL AND (r.boot_id IS NULL OR r.boot_id != ?)")
                .bind(boot.to_string()).fetch_all(&mut *tx).await.map_err(db_error)?;
            for row in rows {
                let id: InvocationId = parse_id(row.try_get("id").map_err(db_error)?)?;
                let outcome = if row.try_get::<String, _>("phase").map_err(db_error)? == "planned" {
                    WorkOutcome::NotExecuted {
                        reason: "previous host exited before dispatch intent".into(),
                    }
                } else {
                    WorkOutcome::ExternalOutcomeUnknown { evidence: "previous host exited after dispatch intent; no verified external receipt".into() }
                };
                sqlx::query("UPDATE invocations SET phase = 'settled', outcome = ? WHERE id = ?")
                    .bind(encode(&outcome)?)
                    .bind(id.to_string())
                    .execute(&mut *tx)
                    .await
                    .map_err(db_error)?;
                keys.extend([
                    Invalidation::Invocation { id },
                    Invalidation::Timeline {
                        session: parse_id(row.try_get("session_id").map_err(db_error)?)?,
                    },
                ]);
            }
        }
        WriteOp::PruneOutbox(through) => {
            let head = version_in(&mut tx).await?;
            if through.epoch != head.epoch || through.seq > head.seq {
                return Err(CommitError::Conflict(
                    "outbox retention cursor is outside this store".into(),
                ));
            }
            sqlx::query("DELETE FROM outbox WHERE commit_seq <= ?")
                .bind(integer(through.seq.0)?)
                .execute(&mut *tx)
                .await
                .map_err(db_error)?;
            sqlx::query(
                "UPDATE store_meta SET outbox_floor = MAX(outbox_floor, ?) WHERE singleton = 1",
            )
            .bind(integer(through.seq.0)?)
            .execute(&mut *tx)
            .await
            .map_err(db_error)?;
        }
        WriteOp::Shutdown | WriteOp::CollectArtifacts { .. } => unreachable!(),
    }
    let receipt = commit_receipt(&mut tx, keys, effect, command.as_ref()).await?;
    if let Some(id) = terminal {
        sqlx::query("UPDATE invocations SET terminal_receipt = ? WHERE id = ?")
            .bind(encode(&receipt)?)
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db_error)?;
    }
    // Recovery may settle several invocations; they share this one atomic receipt.
    sqlx::query("UPDATE invocations SET terminal_receipt = ? WHERE phase = 'settled' AND terminal_receipt IS NULL")
        .bind(encode(&receipt)?).execute(&mut *tx).await.map_err(db_error)?;
    tx.commit().await.map_err(db_error)?;
    Ok(receipt)
}
