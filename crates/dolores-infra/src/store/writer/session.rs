use super::super::{codec::encode, db_error, queries::*};
use dolores_core::{commit::*, identity::*};
use rig_core::conversation::Change;
use sqlx::{Row, SqliteConnection};
use std::collections::BTreeSet;

pub(super) async fn create(
    connection: &mut SqliteConnection,
    session: NewSession,
    keys: &mut BTreeSet<Invalidation>,
) -> CommitResult<CommitEffect> {
    if session.name.trim().is_empty() || !session.workspace.is_absolute() {
        return Err(CommitError::Invalid(
            "session requires a name and absolute workspace".into(),
        ));
    }
    if let Some(parent) = session.parent {
        let valid: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ? AND project_id = ? AND deleted = 0)",
        )
        .bind(parent.to_string())
        .bind(session.project.to_string())
        .fetch_one(&mut *connection)
        .await
        .map_err(db_error)?;
        if !valid {
            return Err(CommitError::Conflict(
                "parent must be a live session in the same project".into(),
            ));
        }
    }
    sqlx::query("INSERT INTO sessions(id, project_id, parent_id, name, workspace, current_branch, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)")
    .bind(session.id.to_string()).bind(session.project.to_string()).bind(session.parent.map(|id| id.to_string()))
    .bind(session.name.trim()).bind(session.workspace.to_str().ok_or_else(|| CommitError::Invalid("workspace must be valid UTF-8".into()))?)
    .bind(session.branch.to_string()).bind(chrono::Utc::now()).execute(&mut *connection).await.map_err(db_error)?;
    sqlx::query("INSERT INTO context_branches(id, session_id) VALUES (?, ?)")
        .bind(session.branch.to_string())
        .bind(session.id.to_string())
        .execute(&mut *connection)
        .await
        .map_err(db_error)?;

    keys.extend([
        Invalidation::Projects,
        Invalidation::Sessions,
        Invalidation::Project {
            id: session.project,
        },
        Invalidation::Session { id: session.id },
    ]);

    Ok(CommitEffect::SessionCreated { id: session.id })
}

pub(super) async fn apply(
    connection: &mut SqliteConnection,
    id: SessionId,
    transaction: SessionTransaction,
    keys: &mut BTreeSet<Invalidation>,
) -> CommitResult<CommitEffect> {
    let mut accepted_run = None;
    if transaction.changes.is_empty() {
        return Err(CommitError::Invalid("empty session transaction".into()));
    }
    if transaction.changes.len() != 1
        && transaction
            .changes
            .iter()
            .any(|change| matches!(change, SessionChange::Tombstone))
    {
        return Err(CommitError::Invalid(
            "deletion cannot be combined with other session changes".into(),
        ));
    }
    let row = sqlx::query("SELECT revision, deleted, project_id FROM sessions WHERE id = ?")
        .bind(id.to_string())
        .fetch_one(&mut *connection)
        .await
        .map_err(db_error)?;
    let revision = unsigned(row.try_get("revision").map_err(db_error)?)?;
    if revision != transaction.expected_revision {
        return Err(CommitError::Conflict("session revision changed".into()));
    }
    if row.try_get::<bool, _>("deleted").map_err(db_error)? {
        return Err(CommitError::Conflict("session is deleted".into()));
    }
    for change in transaction.changes {
        match change {
            SessionChange::Rename { name } => {
                if name.trim().is_empty() {
                    return Err(CommitError::Invalid("empty session name".into()));
                }
                sqlx::query("UPDATE sessions SET name = ? WHERE id = ?")
                    .bind(name.trim())
                    .bind(id.to_string())
                    .execute(&mut *connection)
                    .await
                    .map_err(db_error)?;
                keys.extend([
                    Invalidation::Sessions,
                    Invalidation::Project {
                        id: parse_id(row.try_get("project_id").map_err(db_error)?)?,
                    },
                ]);
            }
            SessionChange::Enqueue { id: run, input } => {
                if input.is_empty() {
                    return Err(CommitError::Invalid("empty run input".into()));
                }
                if accepted_run.is_some() {
                    return Err(CommitError::Invalid(
                        "one command cannot accept multiple runs".into(),
                    ));
                }
                let queued: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM runs WHERE session_id = ? AND status = 'queued'",
                )
                .bind(id.to_string())
                .fetch_one(&mut *connection)
                .await
                .map_err(db_error)?;
                if queued >= 64 {
                    return Err(CommitError::Unavailable(
                        "session input queue is full".into(),
                    ));
                }
                sqlx::query("INSERT INTO runs(id, session_id, input, status, queued_seq, created_at) VALUES (?, ?, ?, 'queued', (SELECT commit_seq + 1 FROM store_meta WHERE singleton = 1), ?)")
                .bind(run.to_string()).bind(id.to_string()).bind(encode(&input)?).bind(chrono::Utc::now())
                .execute(&mut *connection).await.map_err(db_error)?;
                accepted_run = Some(run);
                keys.insert(Invalidation::Run { id: run });
            }
            SessionChange::Activate { id: run, boot } => {
                let changed = sqlx::query("UPDATE runs SET status = 'active', boot_id = ? WHERE id = ? AND session_id = ? AND status = 'queued'")
                .bind(boot.to_string()).bind(run.to_string()).bind(id.to_string()).execute(&mut *connection).await.map_err(db_error)?;
                if changed.rows_affected() != 1 {
                    return Err(CommitError::Conflict("run is not queued".into()));
                }
                keys.insert(Invalidation::Run { id: run });
            }
            SessionChange::Finish { id: run, status } => {
                if !status.is_terminal() {
                    return Err(CommitError::Invalid(
                        "Finish requires a terminal status".into(),
                    ));
                }
                let changed = sqlx::query("UPDATE runs SET status = ? WHERE id = ? AND session_id = ? AND (status = 'active' OR (status = 'queued' AND ?))")
                .bind(status_name(status)).bind(run.to_string()).bind(id.to_string()).bind(status == RunStatus::Stopped)
                .execute(&mut *connection).await.map_err(db_error)?;
                if changed.rows_affected() != 1 {
                    return Err(CommitError::Conflict("run has already ended".into()));
                }
                keys.insert(Invalidation::Run { id: run });
            }
            SessionChange::Edit(edit) => {
                ensure_active_run(&mut *connection, id, edit.run).await?;
                edit_conversation(&mut *connection, id, edit).await?;
                keys.insert(Invalidation::Timeline { session: id });
            }
            SessionChange::PlanWork(work) => {
                if work.session != id || work.phase != WorkPhase::Planned || work.outcome.is_some()
                {
                    return Err(CommitError::Invalid("invalid planned work".into()));
                }
                ensure_active_run(&mut *connection, id, work.run).await?;
                plan_work(&mut *connection, &work).await?;
                keys.insert(Invalidation::Invocation { id: work.id });
            }
            SessionChange::Tombstone => {
                let runs: Vec<String> = sqlx::query_scalar(
                    "SELECT id FROM runs WHERE session_id = ? AND status IN ('queued', 'active')",
                )
                .bind(id.to_string())
                .fetch_all(&mut *connection)
                .await
                .map_err(db_error)?;
                for run in runs {
                    keys.insert(Invalidation::Run { id: parse_id(run)? });
                }
                sqlx::query("UPDATE sessions SET deleted = 1 WHERE id = ?")
                    .bind(id.to_string())
                    .execute(&mut *connection)
                    .await
                    .map_err(db_error)?;
                sqlx::query("UPDATE runs SET status = 'stopped' WHERE session_id = ? AND status IN ('queued', 'active')")
                .bind(id.to_string()).execute(&mut *connection).await.map_err(db_error)?;
                keys.extend([
                    Invalidation::Sessions,
                    Invalidation::Project {
                        id: parse_id(row.try_get("project_id").map_err(db_error)?)?,
                    },
                ]);
            }
        }
    }
    let next = revision
        .checked_add(1)
        .ok_or_else(|| CommitError::Invalid("session revision overflow".into()))?;
    sqlx::query("UPDATE sessions SET revision = ? WHERE id = ?")
        .bind(integer(next)?)
        .bind(id.to_string())
        .execute(&mut *connection)
        .await
        .map_err(db_error)?;
    let effect = CommitEffect::SessionChanged {
        id,
        revision: next,
        accepted_run,
    };
    keys.insert(Invalidation::Session { id });

    Ok(effect)
}

async fn ensure_active_run(
    connection: &mut SqliteConnection,
    session: SessionId,
    run: RunId,
) -> CommitResult<()> {
    let active: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE id = ? AND session_id = ? AND status = 'active')",
    )
    .bind(run.to_string())
    .bind(session.to_string())
    .fetch_one(connection)
    .await
    .map_err(db_error)?;
    if !active {
        return Err(CommitError::Conflict(
            "run is no longer active for this session".into(),
        ));
    }
    Ok(())
}

async fn edit_conversation(
    connection: &mut SqliteConnection,
    session: SessionId,
    edit: ConversationEdit,
) -> CommitResult<()> {
    let (branch, revision): (String, i64) = sqlx::query_as("SELECT b.id, b.revision FROM sessions s JOIN context_branches b ON s.current_branch = b.id WHERE s.id = ?")
        .bind(session.to_string()).fetch_one(&mut *connection).await.map_err(db_error)?;
    if branch != edit.expected.branch.to_string() || unsigned(revision)? != edit.expected.revision {
        return Err(CommitError::Conflict("context version changed".into()));
    }
    let mut conversation = conversation_in(connection, edit.expected.branch).await?;
    let mut first_changed: Option<usize> = None;
    for mut record in edit.changes {
        let changed = match &record.change {
            Change::Push { .. } => Some(conversation.entries().len()),
            Change::Splice { from, .. } => Some(*from),
            Change::Halt { .. } | Change::Aside { .. } => None,
            Change::Reset { .. } => {
                return Err(CommitError::Invalid(
                    "context reset requires a new branch and action receipt".into(),
                ));
            }
        };
        if let Some(changed) = changed {
            first_changed = Some(first_changed.map_or(changed, |previous| previous.min(changed)));
        }
        record
            .at
            .get_or_insert_with(|| chrono::Utc::now().timestamp_millis().max(0) as u64);
        conversation.apply(&record).map_err(|error| {
            CommitError::Invalid(format!("invalid conversation change: {error}"))
        })?;
        sqlx::query(
            "INSERT INTO conversation_changes(branch_id, revision, record) VALUES (?, ?, ?)",
        )
        .bind(&branch)
        .bind(integer(conversation.revision())?)
        .bind(encode(&record)?)
        .execute(&mut *connection)
        .await
        .map_err(db_error)?;
    }
    for id in edit.observations {
        let work = work_in(connection, id).await?;
        if work.session != session
            || work.run != edit.run
            || work.context.branch != edit.expected.branch
            || work.outcome.is_none()
        {
            return Err(CommitError::Conflict(
                "result is not observable by this context".into(),
            ));
        }
        sqlx::query(
            "INSERT INTO observations(invocation_id, branch_id, revision) VALUES (?, ?, ?)",
        )
        .bind(id.to_string())
        .bind(&branch)
        .bind(integer(conversation.revision())?)
        .execute(&mut *connection)
        .await
        .map_err(db_error)?;
    }
    sqlx::query("UPDATE context_branches SET revision = ? WHERE id = ?")
        .bind(integer(conversation.revision())?)
        .bind(&branch)
        .execute(&mut *connection)
        .await
        .map_err(db_error)?;
    // Append rewrites only the new suffix; splice also updates displaced ordinals.
    // The full SDK log remains authoritative, and both projections commit together.
    let Some(from) = first_changed else {
        return Ok(());
    };
    sqlx::query("DELETE FROM conversation_entries WHERE branch_id = ? AND ordinal >= ?")
        .bind(&branch)
        .bind(integer(from as u64)?)
        .execute(&mut *connection)
        .await
        .map_err(db_error)?;
    for (ordinal, entry) in conversation.entries().enumerate().skip(from) {
        let value = conversation
            .entry(ordinal)
            .expect("entry was just enumerated");
        sqlx::query("INSERT INTO conversation_entries(branch_id, message_id, ordinal, entry) VALUES (?, ?, ?, ?)")
            .bind(&branch).bind(entry.id.to_string()).bind(integer(ordinal as u64)?).bind(encode(&value)?)
            .execute(&mut *connection).await.map_err(db_error)?;
    }
    Ok(())
}

async fn plan_work(connection: &mut SqliteConnection, work: &WorkRecord) -> CommitResult<()> {
    let head: (String, i64) = sqlx::query_as("SELECT b.id, b.revision FROM sessions s JOIN context_branches b ON b.id = s.current_branch WHERE s.id = ?")
        .bind(work.session.to_string()).fetch_one(&mut *connection).await.map_err(db_error)?;
    if head.0 != work.context.branch.to_string() || unsigned(head.1)? < work.context.revision {
        return Err(CommitError::Conflict(
            "work belongs to an obsolete context".into(),
        ));
    }
    if let WorkSpec::Model { step, request } = &work.spec {
        request
            .validate_message_content()
            .map_err(|error| CommitError::Invalid(error.to_string()))?;
        let previous: Option<(String, String, i64, String)> = sqlx::query_as(
            "SELECT run_id, branch_id, context_revision, request FROM steps WHERE id = ?",
        )
        .bind(step.to_string())
        .fetch_optional(&mut *connection)
        .await
        .map_err(db_error)?;
        let encoded = encode(request)?;
        if let Some((run, branch, revision, saved)) = previous {
            if run != work.run.to_string()
                || branch != work.context.branch.to_string()
                || unsigned(revision)? != work.context.revision
                || saved != encoded
            {
                return Err(CommitError::Conflict(
                    "retry changed its fixed request plan".into(),
                ));
            }
        } else {
            sqlx::query("INSERT INTO steps(id, run_id, branch_id, context_revision, request) VALUES (?, ?, ?, ?, ?)")
                .bind(step.to_string()).bind(work.run.to_string()).bind(work.context.branch.to_string())
                .bind(integer(work.context.revision)?).bind(encoded).execute(&mut *connection).await.map_err(db_error)?;
        }
    }
    sqlx::query("INSERT INTO invocations(id, session_id, run_id, branch_id, context_revision, spec, phase) VALUES (?, ?, ?, ?, ?, ?, 'planned')")
        .bind(work.id.to_string()).bind(work.session.to_string()).bind(work.run.to_string()).bind(work.context.branch.to_string())
        .bind(integer(work.context.revision)?).bind(encode(&work.spec)?).execute(connection).await.map_err(db_error)?;
    Ok(())
}
