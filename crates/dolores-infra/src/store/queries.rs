use super::{Store, codec::decode, db_error};
use dolores_core::{commit::*, identity::*};
use rig_core::conversation::{ChangeRecord, Conversation, Entry, MessageId};
use sqlx::{Row, SqliteConnection, SqlitePool};
use std::{collections::BTreeSet, str::FromStr};

pub struct OutboxPage {
    /// Read snapshot watermark. This is not the continuation cursor.
    pub version: StoreVersion,
    pub data: Vec<InvalidationBatch>,
    pub next: StoreVersion,
    pub has_more: bool,
}

/// A page cannot be combined with pages from a different context revision.
pub struct TimelinePage {
    pub version: StoreVersion,
    pub context: ContextVersion,
    pub data: Vec<Entry>,
    pub next: Option<MessageId>,
    pub has_more: bool,
}

pub(super) fn parse_id<T: FromStr>(value: String) -> CommitResult<T>
where
    T::Err: std::fmt::Display,
{
    value
        .parse()
        .map_err(|error| CommitError::Corrupt(format!("invalid stored identity: {error}")))
}
pub(super) fn unsigned(value: i64) -> CommitResult<u64> {
    u64::try_from(value).map_err(|_| CommitError::Corrupt("negative stored revision".into()))
}
pub(super) fn integer(value: u64) -> CommitResult<i64> {
    i64::try_from(value)
        .map_err(|_| CommitError::Invalid("revision exceeds SQLite integer range".into()))
}
pub(super) async fn version(pool: &SqlitePool) -> CommitResult<StoreVersion> {
    let mut connection = pool.acquire().await.map_err(db_error)?;
    version_in(&mut connection).await
}
pub(super) async fn version_in(connection: &mut SqliteConnection) -> CommitResult<StoreVersion> {
    let row = sqlx::query("SELECT store_epoch, commit_seq FROM store_meta WHERE singleton = 1")
        .fetch_one(connection)
        .await
        .map_err(db_error)?;
    Ok(StoreVersion {
        epoch: parse_id(row.try_get("store_epoch").map_err(db_error)?)?,
        seq: CommitSeq(unsigned(row.try_get("commit_seq").map_err(db_error)?)?),
    })
}

pub(super) async fn conversation_in(
    connection: &mut SqliteConnection,
    branch: BranchId,
) -> CommitResult<Conversation> {
    let rows = sqlx::query(
        "SELECT revision, record FROM conversation_changes WHERE branch_id = ? ORDER BY revision",
    )
    .bind(branch.to_string())
    .fetch_all(&mut *connection)
    .await
    .map_err(db_error)?;
    let mut conversation = Conversation::new();
    for (index, row) in rows.into_iter().enumerate() {
        if unsigned(row.try_get("revision").map_err(db_error)?)? != index as u64 + 1 {
            return Err(CommitError::Corrupt(
                "conversation log has a revision gap".into(),
            ));
        }
        let record: ChangeRecord = decode(row.try_get("record").map_err(db_error)?)?;
        conversation
            .apply(&record)
            .map_err(|error| CommitError::Corrupt(format!("invalid conversation log: {error}")))?;
    }
    Ok(conversation)
}

pub(super) async fn session_in(
    connection: &mut SqliteConnection,
    id: SessionId,
) -> CommitResult<SessionSnapshot> {
    let row = sqlx::query("SELECT s.*, b.revision AS context_revision FROM sessions s JOIN context_branches b ON b.id = s.current_branch WHERE s.id = ?")
        .bind(id.to_string()).fetch_one(&mut *connection).await.map_err(db_error)?;
    let branch = parse_id(row.try_get("current_branch").map_err(db_error)?)?;
    let session = NewSession {
        id,
        project: parse_id(row.try_get("project_id").map_err(db_error)?)?,
        parent: row
            .try_get::<Option<String>, _>("parent_id")
            .map_err(db_error)?
            .map(parse_id)
            .transpose()?,
        name: row.try_get("name").map_err(db_error)?,
        workspace: row
            .try_get::<String, _>("workspace")
            .map_err(db_error)?
            .into(),
        branch,
    };
    let revision = unsigned(row.try_get("revision").map_err(db_error)?)?;
    let context = ContextVersion {
        branch,
        revision: unsigned(row.try_get("context_revision").map_err(db_error)?)?,
    };
    let conversation = conversation_in(connection, branch).await?;
    if conversation.revision() != context.revision {
        return Err(CommitError::Corrupt(
            "conversation head disagrees with its log".into(),
        ));
    }
    let rows = sqlx::query("SELECT * FROM runs WHERE session_id = ? AND status IN ('queued', 'active') ORDER BY queued_seq, id")
        .bind(id.to_string()).fetch_all(&mut *connection).await.map_err(db_error)?;
    let mut runs = Vec::with_capacity(rows.len());
    for row in rows {
        runs.push(RunRecord {
            id: parse_id(row.try_get("id").map_err(db_error)?)?,
            session: id,
            input: decode(row.try_get("input").map_err(db_error)?)?,
            status: decode_status(row.try_get("status").map_err(db_error)?)?,
            boot: row
                .try_get::<Option<String>, _>("boot_id")
                .map_err(db_error)?
                .map(parse_id)
                .transpose()?,
            created_at: row.try_get("created_at").map_err(db_error)?,
        });
    }
    Ok(SessionSnapshot {
        session,
        revision,
        context,
        conversation,
        deleted: row.try_get("deleted").map_err(db_error)?,
        runs,
    })
}

pub(super) fn status_name(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Queued => "queued",
        RunStatus::Active => "active",
        RunStatus::Answered => "answered",
        RunStatus::Stopped => "stopped",
        RunStatus::Failed => "failed",
        RunStatus::BudgetExhausted => "budget_exhausted",
        RunStatus::Interrupted => "interrupted",
    }
}
pub(super) fn decode_status(value: &str) -> CommitResult<RunStatus> {
    serde_json::from_value(serde_json::Value::String(value.to_string()))
        .map_err(|error| CommitError::Corrupt(error.to_string()))
}

pub(super) async fn work_in(
    connection: &mut SqliteConnection,
    id: InvocationId,
) -> CommitResult<WorkRecord> {
    let row = sqlx::query("SELECT * FROM invocations WHERE id = ?")
        .bind(id.to_string())
        .fetch_one(connection)
        .await
        .map_err(db_error)?;
    Ok(WorkRecord {
        id,
        session: parse_id(row.try_get("session_id").map_err(db_error)?)?,
        run: parse_id(row.try_get("run_id").map_err(db_error)?)?,
        context: ContextVersion {
            branch: parse_id(row.try_get("branch_id").map_err(db_error)?)?,
            revision: unsigned(row.try_get("context_revision").map_err(db_error)?)?,
        },
        spec: decode(row.try_get("spec").map_err(db_error)?)?,
        phase: serde_json::from_value(serde_json::Value::String(
            row.try_get("phase").map_err(db_error)?,
        ))
        .map_err(|error| CommitError::Corrupt(error.to_string()))?,
        outcome: row
            .try_get::<Option<String>, _>("outcome")
            .map_err(db_error)?
            .map(|value| decode(&value))
            .transpose()?,
    })
}

impl Store {
    pub async fn version(&self) -> CommitResult<StoreVersion> {
        version(&self.inner.readers).await
    }
    pub async fn data_space(&self) -> CommitResult<DataSpaceId> {
        let value = sqlx::query_scalar("SELECT data_space FROM store_meta WHERE singleton = 1")
            .fetch_one(&self.inner.readers)
            .await
            .map_err(db_error)?;
        parse_id(value)
    }
    pub async fn session(&self, id: SessionId) -> CommitResult<Snapshot<SessionSnapshot>> {
        let mut tx = self.inner.readers.begin().await.map_err(db_error)?;
        let version = version_in(&mut tx).await?;
        let data = session_in(&mut tx, id).await?;
        tx.commit().await.map_err(db_error)?;
        Ok(Snapshot { version, data })
    }
    pub async fn projects(&self) -> CommitResult<Snapshot<Vec<Project>>> {
        let mut tx = self.inner.readers.begin().await.map_err(db_error)?;
        let version = version_in(&mut tx).await?;
        let rows = sqlx::query("SELECT * FROM projects ORDER BY name, id")
            .fetch_all(&mut *tx)
            .await
            .map_err(db_error)?;
        let data = rows
            .into_iter()
            .map(|row| {
                Ok(Project {
                    id: parse_id(row.try_get("id").map_err(db_error)?)?,
                    name: row.try_get("name").map_err(db_error)?,
                    workspace: row
                        .try_get::<Option<String>, _>("workspace")
                        .map_err(db_error)?
                        .map(Into::into),
                })
            })
            .collect::<CommitResult<Vec<_>>>()?;
        tx.commit().await.map_err(db_error)?;
        Ok(Snapshot { version, data })
    }
    pub async fn sessions(
        &self,
        project: Option<ProjectId>,
        limit: u32,
    ) -> CommitResult<Snapshot<Vec<NewSession>>> {
        let mut tx = self.inner.readers.begin().await.map_err(db_error)?;
        let version = version_in(&mut tx).await?;
        let rows = sqlx::query("SELECT * FROM sessions WHERE deleted = 0 AND (? IS NULL OR project_id = ?) ORDER BY created_at DESC, id DESC LIMIT ?")
            .bind(project.map(|id| id.to_string())).bind(project.map(|id| id.to_string())).bind(limit.clamp(1, 1000))
            .fetch_all(&mut *tx).await.map_err(db_error)?;
        let data = rows
            .into_iter()
            .map(|row| {
                Ok(NewSession {
                    id: parse_id(row.try_get("id").map_err(db_error)?)?,
                    project: parse_id(row.try_get("project_id").map_err(db_error)?)?,
                    parent: row
                        .try_get::<Option<String>, _>("parent_id")
                        .map_err(db_error)?
                        .map(parse_id)
                        .transpose()?,
                    name: row.try_get("name").map_err(db_error)?,
                    workspace: row
                        .try_get::<String, _>("workspace")
                        .map_err(db_error)?
                        .into(),
                    branch: parse_id(row.try_get("current_branch").map_err(db_error)?)?,
                })
            })
            .collect::<CommitResult<Vec<_>>>()?;
        tx.commit().await.map_err(db_error)?;
        Ok(Snapshot { version, data })
    }
    pub async fn work(&self, id: InvocationId) -> CommitResult<Snapshot<WorkRecord>> {
        let mut tx = self.inner.readers.begin().await.map_err(db_error)?;
        let version = version_in(&mut tx).await?;
        let data = work_in(&mut tx, id).await?;
        tx.commit().await.map_err(db_error)?;
        Ok(Snapshot { version, data })
    }
    pub async fn receipt(
        &self,
        principal: &str,
        id: CommandId,
    ) -> CommitResult<Option<CommitReceipt>> {
        let value: Option<String> = sqlx::query_scalar(
            "SELECT receipt FROM command_receipts WHERE principal = ? AND command_id = ?",
        )
        .bind(principal)
        .bind(id.to_string())
        .fetch_optional(&self.inner.readers)
        .await
        .map_err(db_error)?;
        value.map(|value| decode(&value)).transpose()
    }
    pub async fn outbox(&self, after: StoreVersion, limit: u32) -> CommitResult<OutboxPage> {
        let mut tx = self.inner.readers.begin().await.map_err(db_error)?;
        let version = version_in(&mut tx).await?;
        if after.epoch != version.epoch || after.seq > version.seq {
            return Err(CommitError::Conflict(
                "outbox cursor requires a full resync".into(),
            ));
        }
        let floor: i64 =
            sqlx::query_scalar("SELECT outbox_floor FROM store_meta WHERE singleton = 1")
                .fetch_one(&mut *tx)
                .await
                .map_err(db_error)?;
        if after.seq.0 < unsigned(floor)? {
            return Err(CommitError::Conflict(
                "outbox cursor expired; full resync required".into(),
            ));
        }
        let limit = limit.clamp(1, 1000);
        let rows = sqlx::query(
            "SELECT commit_seq, keys FROM outbox WHERE commit_seq > ? ORDER BY commit_seq LIMIT ?",
        )
        .bind(integer(after.seq.0)?)
        .bind(limit + 1)
        .fetch_all(&mut *tx)
        .await
        .map_err(db_error)?;
        let has_more = rows.len() > limit as usize;
        let data = rows
            .into_iter()
            .take(limit as usize)
            .map(|row| {
                Ok(InvalidationBatch {
                    version: StoreVersion {
                        epoch: version.epoch,
                        seq: CommitSeq(unsigned(row.try_get("commit_seq").map_err(db_error)?)?),
                    },
                    keys: decode::<BTreeSet<Invalidation>>(row.try_get("keys").map_err(db_error)?)?,
                })
            })
            .collect::<CommitResult<Vec<_>>>()?;
        let next = data.last().map(|batch| batch.version).unwrap_or(after);
        for (offset, batch) in data.iter().enumerate() {
            if batch.version.seq.0 != after.seq.0 + offset as u64 + 1 {
                return Err(CommitError::Corrupt(
                    "transactional outbox has a gap".into(),
                ));
            }
        }
        if !has_more && next.seq != version.seq {
            return Err(CommitError::Corrupt(
                "outbox ends before the committed watermark".into(),
            ));
        }
        tx.commit().await.map_err(db_error)?;
        Ok(OutboxPage {
            version,
            data,
            next,
            has_more,
        })
    }
    /// Message identity anchors the page; edits invalidate the context version.
    pub async fn timeline(
        &self,
        session: SessionId,
        context: ContextVersion,
        after: Option<MessageId>,
        limit: u32,
    ) -> CommitResult<TimelinePage> {
        let mut tx = self.inner.readers.begin().await.map_err(db_error)?;
        let version = version_in(&mut tx).await?;
        let branch: Option<(String, i64)> =
            sqlx::query_as("SELECT session_id, revision FROM context_branches WHERE id = ?")
                .bind(context.branch.to_string())
                .fetch_optional(&mut *tx)
                .await
                .map_err(db_error)?;
        let Some((owner, revision)) = branch else {
            return Err(CommitError::NotFound("context branch".into()));
        };
        if owner != session.to_string() {
            return Err(CommitError::NotFound("context branch".into()));
        }
        if unsigned(revision)? != context.revision {
            return Err(CommitError::Conflict(
                "context changed; discard old timeline pages".into(),
            ));
        }
        let ordinal = if let Some(anchor) = after {
            sqlx::query_scalar::<_, i64>(
                "SELECT ordinal FROM conversation_entries WHERE branch_id = ? AND message_id = ?",
            )
            .bind(context.branch.to_string())
            .bind(anchor.to_string())
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_error)?
            .ok_or_else(|| CommitError::Conflict("timeline anchor no longer exists".into()))?
        } else {
            -1
        };
        let limit = limit.clamp(1, 1000);
        let rows: Vec<String> = sqlx::query_scalar("SELECT entry FROM conversation_entries WHERE branch_id = ? AND ordinal > ? ORDER BY ordinal LIMIT ?")
            .bind(context.branch.to_string()).bind(ordinal).bind(limit + 1)
            .fetch_all(&mut *tx).await.map_err(db_error)?;
        let has_more = rows.len() > limit as usize;
        let data = rows
            .iter()
            .take(limit as usize)
            .map(|value| decode::<Entry>(value))
            .collect::<CommitResult<Vec<_>>>()?;
        let next =
            match data.last() {
                Some(entry) => Some(entry.id.ok_or_else(|| {
                    CommitError::Corrupt("timeline entry has no identity".into())
                })?),
                None => after,
            };
        tx.commit().await.map_err(db_error)?;
        Ok(TimelinePage {
            version,
            context,
            data,
            next,
            has_more,
        })
    }
}
