//! SQLite host adapter. Facts, receipts, input status, media and timeline projection
//! share one transaction; no database handle crosses into the agent kernel.
use crate::{database::model::ConversationData, storage::SessionStore};
use async_trait::async_trait;
use dolores_core::agent::{journal::*, *};
use fs2::FileExt;
use sqlx::{Row, SqlitePool};
use std::{
    fs::{File, OpenOptions},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub struct SqliteAgentJournal {
    session: SessionStore,
    serial: tokio::sync::Mutex<()>,
    ownership: parking_lot::Mutex<Option<File>>,
    opened: AtomicBool,
    usage_projection: Option<SqlitePool>,
    wake: Arc<tokio::sync::Notify>,
    stop: tokio_util::sync::CancellationToken,
    worker: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
}
impl SqliteAgentJournal {
    pub async fn reconcile_projection(
        session: &SessionStore,
        global: &SqlitePool,
    ) -> anyhow::Result<()> {
        let pool = session.conversation_pool();
        super::journal_projection::project_configuration(pool, global, session.session_id())
            .await?;
        let (generation, sequence): (String, i64) = sqlx::query_as(
            "SELECT store_generation,last_commit_seq FROM session_meta WHERE singleton=1",
        )
        .fetch_one(pool)
        .await?;
        let previous: Option<(String, i64)> = sqlx::query_as(
            "SELECT generation,commit_seq FROM conversation_projection WHERE session_id=?",
        )
        .bind(session.session_id())
        .fetch_optional(global)
        .await?;
        let pending: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM outbox WHERE delivered=0 AND commit_seq<=?)",
        )
        .bind(sequence)
        .fetch_one(pool)
        .await?;
        if !pending
            && previous
                .as_ref()
                .is_some_and(|(g, s)| g == &generation && *s == sequence)
        {
            return Ok(());
        }
        super::journal_projection::project(pool, global, session.session_id(), sequence).await?;
        crate::events::notify::service_notify(
            crate::events::notify::ServiceNotification::conversation_committed(
                session.session_id(),
                &generation,
                sequence,
            ),
        );
        sqlx::query("UPDATE outbox SET delivered=1 WHERE commit_seq<=?")
            .bind(sequence)
            .execute(pool)
            .await?;
        Ok(())
    }
    pub fn new(session: SessionStore, usage_projection: Option<SqlitePool>) -> Arc<Self> {
        Arc::new(Self {
            session,
            serial: tokio::sync::Mutex::new(()),
            ownership: Default::default(),
            opened: AtomicBool::new(false),
            usage_projection,
            wake: Arc::new(tokio::sync::Notify::new()),
            stop: tokio_util::sync::CancellationToken::new(),
            worker: Default::default(),
        })
    }
    pub async fn lookup_input(
        session: &SessionStore,
        command_key: &str,
    ) -> anyhow::Result<Option<(InputReceipt, String, Option<String>)>> {
        let row=sqlx::query("SELECT input_id,run_id,accepted_commit_seq,status,reason FROM inputs WHERE command_key=?").bind(command_key).fetch_optional(session.conversation_pool()).await?;
        let Some(row) = row else { return Ok(None) };
        let fact: Option<(String,)> =
            sqlx::query_as("SELECT facts_json FROM commits WHERE command_key=?")
                .bind(format!("input:{command_key}"))
                .fetch_optional(session.conversation_pool())
                .await?;
        if let Some((facts,)) = fact {
            for fact in crate::storage::conversation::facts::unpack(
                session.conversation_pool(),
                serde_json::from_str(&facts)?,
            )
            .await?
            {
                if let Fact::InputAccepted { receipt, .. } = fact {
                    return Ok(Some((receipt, row.get("status"), row.get("reason"))));
                }
            }
        }
        anyhow::bail!("input receipt is missing its immutable commit")
    }
    fn pool(&self) -> &SqlitePool {
        self.session.conversation_pool()
    }
    async fn read_commits_from(&self, from: i64) -> Result<Vec<CommitReceipt>> {
        let rows = sqlx::query(
            "SELECT commit_seq,facts_json FROM commits WHERE commit_seq>=? ORDER BY commit_seq",
        )
        .bind(from)
        .fetch_all(self.pool())
        .await
        .map_err(db_error)?;
        let mut commits = vec![];
        for row in rows {
            let facts = crate::storage::conversation::facts::unpack(
                self.pool(),
                serde_json::from_str(row.get::<&str, _>("facts_json")).map_err(db_error)?,
            )
            .await
            .map_err(db_error)?;
            commits.push(CommitReceipt {
                sequence: row.get::<i64, _>("commit_seq") as u64,
                facts,
            });
        }
        Ok(commits)
    }
    async fn commit_projected(
        &self,
        key: &str,
        mut facts: Vec<Fact>,
        truncate_from: Option<i64>,
    ) -> Result<CommitReceipt> {
        let _serial = self.serial.lock().await;
        let fingerprint =
            crate::storage::conversation::facts::fingerprint(&facts).map_err(db_error)?;
        let existing: Option<(String, String, i64)> = sqlx::query_as(
            "SELECT fingerprint,facts_json,commit_seq FROM commits WHERE command_key=?",
        )
        .bind(key)
        .fetch_optional(self.pool())
        .await
        .map_err(db_error)?;
        if let Some((previous, stored, sequence)) = existing {
            if previous != fingerprint {
                return Err(RuntimeError::new(
                    "command_conflict",
                    "commit key reused with different facts",
                ));
            }
            return Ok(CommitReceipt {
                sequence: sequence as u64,
                facts: crate::storage::conversation::facts::unpack(
                    self.pool(),
                    serde_json::from_str(&stored).map_err(db_error)?,
                )
                .await
                .map_err(db_error)?,
            });
        }
        if !self.opened.load(Ordering::Acquire) {
            return Err(RuntimeError::new(
                "ownership",
                "journal write lease is closed",
            ));
        }
        let _files = crate::storage::conversation::files::lock(self.pool())
            .await
            .map_err(db_error)?;
        let mut tx = self.pool().begin().await.map_err(db_error)?;
        let sequence:i64=sqlx::query_scalar("UPDATE session_meta SET last_commit_seq=last_commit_seq+1 WHERE singleton=1 RETURNING last_commit_seq").fetch_one(&mut *tx).await.map_err(db_error)?;
        sqlx::query("INSERT INTO commits VALUES(?,?,?,1,'[]',?)")
            .bind(sequence)
            .bind(key)
            .bind(fingerprint)
            .bind(chrono::Utc::now().to_rfc3339())
            .execute(&mut *tx)
            .await
            .map_err(db_error)?;
        if let Some(start) = truncate_from {
            sqlx::query("INSERT INTO history_actions SELECT history_revision+1,?,last_message_seq,current_epoch,? FROM session_meta WHERE singleton=1").bind(start).bind(sequence).execute(&mut *tx).await.map_err(db_error)?;
            sqlx::query(
                "UPDATE session_meta SET history_revision=history_revision+1 WHERE singleton=1",
            )
            .execute(&mut *tx)
            .await
            .map_err(db_error)?;
        }
        let stored = crate::storage::conversation::facts::pack(&mut tx, &mut facts, sequence)
            .await
            .map_err(db_error)?;
        sqlx::query("UPDATE commits SET facts_json=? WHERE commit_seq=?")
            .bind(serde_json::to_string(&stored).map_err(db_error)?)
            .bind(sequence)
            .execute(&mut *tx)
            .await
            .map_err(db_error)?;
        sqlx::query("INSERT INTO outbox(commit_seq) VALUES(?)")
            .bind(sequence)
            .execute(&mut *tx)
            .await
            .map_err(db_error)?;
        tx.commit().await.map_err(db_error)?;
        let receipt = CommitReceipt {
            sequence: sequence as u64,
            facts: crate::storage::conversation::facts::unpack(self.pool(), stored)
                .await
                .map_err(db_error)?,
        };
        let generation: String =
            sqlx::query_scalar("SELECT store_generation FROM session_meta WHERE singleton=1")
                .fetch_one(self.pool())
                .await
                .map_err(db_error)?;
        super::journal_projection::publish(self.session.session_id(), &generation, &receipt);
        self.wake.notify_one();
        Ok(receipt)
    }

    /// Administrative edit after the runtime has fully released its journal.
    /// A history mask and its replacement context share one acknowledged commit.
    pub async fn truncate(
        session: SessionStore,
        start_id: i64,
        expected_revision: Option<i64>,
        command_key: Option<String>,
    ) -> anyhow::Result<Vec<ConversationData>> {
        let owned = tokio::spawn(Self::truncate_owned(
            session,
            start_id,
            expected_revision,
            command_key,
        ));
        owned.await?
    }
    async fn truncate_owned(
        session: SessionStore,
        start_id: i64,
        expected_revision: Option<i64>,
        command_key: Option<String>,
    ) -> anyhow::Result<Vec<ConversationData>> {
        let journal = Self::new(session.clone(), None);
        let restored = journal.open(session.session_id()).await?;
        let result = async {
            let key=format!("history:{}",command_key.unwrap_or_else(new_id));
            let existing:Option<(i64,i64)>=sqlx::query_as("SELECT h.from_seq,h.revision FROM history_actions h JOIN commits c ON c.commit_seq=h.commit_seq WHERE c.command_key=?").bind(&key).fetch_optional(session.read_pool()).await?;
            if let Some((original,revision))=existing {
                anyhow::ensure!(original==start_id && expected_revision.is_none_or(|r|r==revision-1),"history command key reused with different parameters");
                return Ok(ConversationData::query_latest(session.read_pool(),1000).await?.items);
            }
            let revision:i64=sqlx::query_scalar("SELECT history_revision FROM session_meta WHERE singleton=1").fetch_one(session.read_pool()).await?;
            anyhow::ensure!(expected_revision.is_none_or(|r|r==revision),"resync_required: history changed before the edit");
            anyhow::ensure!(!ConversationData::query_by_ids(session.read_pool(),&[start_id]).await?.is_empty(),"resync_required: history anchor is no longer visible");
            let anchor=ConversationData::find_by_id(session.read_pool(),&start_id).await?;
            anyhow::ensure!(matches!(&anchor.message,rig_core::message::Message::User{content} if !content.iter().any(|p|matches!(p,rig_core::message::UserContent::ToolResult(_)))) && anchor.synthetic_by.is_none(),"history edit must start at a user message");
            let boundary:i64=sqlx::query_scalar("SELECT commit_seq FROM messages WHERE seq=?").bind(start_id).fetch_one(session.read_pool()).await?;
            let mut refs=vec![];
            // Reconstruct the adopted context at the original acceptance boundary,
            // rather than treating chronological rows as model context.
            let values:Vec<String>=sqlx::query_scalar("SELECT facts_json FROM commits WHERE commit_seq<? ORDER BY commit_seq").bind(boundary).fetch_all(session.read_pool()).await?;
            for value in values {
                let facts:Vec<serde_json::Value>=serde_json::from_str(&value)?;
                for fact in facts {if fact["fact"]=="messages_applied" {
                    if fact["reset"].as_bool()==Some(true){refs.clear();}
                    for message in fact["messages"].as_array().into_iter().flatten(){if let Some(id)=message["$message"].as_str().or_else(||message["$archived_message"].as_str()){refs.push(id.to_string());}}
                }}
            }
            let mut context=vec![];
            let mut connection=session.read_pool().acquire().await?;
            for id in refs {context.push(crate::storage::conversation::records::load_record_on(&mut connection,&id).await?);}
            // A steering input can arrive between call and feedback. Reusing
            // that boundary requires the already recorded final feedback; no
            // external operation may be rerun to manufacture a result.
            let mut completed=std::collections::HashSet::new();
            for message in &context {if let Some(reference)=message.metadata.get("call_ref").and_then(|v|serde_json::from_value::<CallRef>(v.clone()).ok()){completed.insert((reference.message_id,reference.content_index));}}
            let mut feedback=vec![];
            for message in &context {if let rig_core::message::Message::Assistant(assistant)=&message.message {for (index,part) in assistant.content.iter().enumerate(){if matches!(part,rig_core::message::AssistantContent::ToolCall(_)) && !completed.contains(&(message.id.clone(),index)) {
                let id:Option<String>=sqlx::query_scalar("SELECT result_message_id FROM tool_result_index WHERE call_message_id=? AND call_content_index=?").bind(&message.id).bind(index as i64).fetch_optional(&mut *connection).await?;
                let id=id.ok_or_else(||anyhow::anyhow!("history boundary has an unresolved tool call"))?;
                if !context.iter().any(|m|m.id==id)&&!feedback.iter().any(|m:&RecordedMessage|m.id==id){feedback.push(crate::storage::conversation::records::load_record_on(&mut connection,&id).await?);}
            }}}}
            context.extend(feedback);
            drop(connection);
            let rows=ConversationData::query_by_ids(session.read_pool(),&sqlx::query_scalar::<_,i64>("SELECT seq FROM messages WHERE seq<? ORDER BY seq").bind(start_id).fetch_all(session.read_pool()).await?).await?;
            journal
                .commit_projected(
                    &key,
                    vec![Fact::MessagesApplied {
                        run_id: String::new(),
                        version: restored.version + 1,
                        messages: context,
                        reset: true,
                    }],
                    Some(start_id),
                )
                .await?;
            Ok::<_, anyhow::Error>(rows)
        }
        .await;
        journal.close().await?;
        result
    }
}

fn db_error(error: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::new("journal", error.to_string())
}

#[async_trait]
impl AgentJournal for SqliteAgentJournal {
    async fn run_exists(&self, id: &str) -> Result<bool> {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM runs WHERE run_id=?)")
            .bind(id)
            .fetch_one(self.pool())
            .await
            .map_err(db_error)
    }
    async fn read_messages(&self, ids: &[String]) -> Result<Vec<RecordedMessage>> {
        let mut connection = self.pool().acquire().await.map_err(db_error)?;
        let mut messages = Vec::with_capacity(ids.len());
        for id in ids {
            messages.push(
                crate::storage::conversation::records::load_record_on(&mut connection, id)
                    .await
                    .map_err(db_error)?,
            );
        }
        Ok(messages)
    }
    async fn open(&self, _agent_id: &str) -> Result<RestoredAgent> {
        let _serial = self.serial.lock().await;
        if self.opened.load(Ordering::Acquire) {
            return Err(RuntimeError::new("ownership", "journal already open"));
        }
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(
                self.session
                    .conversation_db()
                    .with_extension("runtime.lock"),
            )
            .map_err(db_error)?;
        file.try_lock_exclusive().map_err(|e| {
            RuntimeError::new(
                "ownership",
                format!("agent journal is owned by another runtime: {e}"),
            )
        })?;
        crate::storage::conversation::schema::validate(self.pool(), self.session.session_id())
            .await
            .map_err(db_error)?;
        let interrupted = crate::database::model::AgentInputRequestData::interrupt_pending(
            self.pool(),
            self.session.session_id(),
        )
        .await
        .map_err(db_error)?;
        for id in interrupted {
            crate::events::notify::service_notify(
                crate::events::notify::ServiceNotification::agent_input_request_changed(
                    self.session.session_id(),
                    &id,
                ),
            );
        }
        let base = crate::storage::conversation::facts::restored(self.pool())
            .await
            .map_err(db_error)?;
        let first: Option<i64> = sqlx::query_scalar(
            "SELECT MIN(seq) FROM (SELECT queued_commit_seq AS seq FROM runs WHERE finished_commit_seq IS NULL UNION ALL SELECT c.commit_seq FROM agent_control_records c WHERE (c.event_kind='scope_opened' AND NOT EXISTS(SELECT 1 FROM agent_control_records resolved WHERE resolved.scope_id=c.scope_id AND resolved.event_kind='scope_closed')) OR (c.event_kind='delivery_prepared' AND NOT EXISTS(SELECT 1 FROM agent_control_records resolved WHERE resolved.message_id=c.message_id AND resolved.event_kind='delivery_settled')))",
        )
        .fetch_one(self.pool())
        .await
        .map_err(db_error)?;
        let commits = if let Some(first) = first {
            self.read_commits_from(first).await?
        } else {
            vec![]
        };
        let (restored, mut recovery) =
            super::journal_recovery::restore(&commits, &self.session, base).await?;
        recovery.extend(
            super::journal_cooperation::recover(
                &commits,
                &self.session,
                self.usage_projection.as_ref(),
            )
            .await?,
        );
        *self.ownership.lock() = Some(file);
        self.opened.store(true, Ordering::Release);
        drop(_serial);
        if !recovery.is_empty() {
            self.commit(&format!("recover:{}", restored.sequence), recovery)
                .await?;
        }
        if let Some(row) =
            sqlx::query("SELECT outcome_hash FROM runs ORDER BY queued_commit_seq DESC LIMIT 1")
                .fetch_optional(self.pool())
                .await
                .map_err(db_error)?
        {
            if let Some(hash) = row.get::<Option<String>, _>("outcome_hash") {
                let outcome = crate::storage::conversation::resources::json(self.pool(), &hash)
                    .await
                    .map_err(db_error)?;
                let generation: String = sqlx::query_scalar(
                    "SELECT store_generation FROM session_meta WHERE singleton=1",
                )
                .fetch_one(self.pool())
                .await
                .map_err(db_error)?;
                super::journal_projection::publish(
                    self.session.session_id(),
                    &generation,
                    &CommitReceipt {
                        sequence: restored.sequence,
                        facts: vec![Fact::RunFinished { outcome }],
                    },
                );
            }
        }
        *self.worker.lock().await = Some(tokio::spawn(super::journal_projection::consume(
            self.pool().clone(),
            self.usage_projection.clone(),
            self.session.session_id().into(),
            self.wake.clone(),
            self.stop.clone(),
        )));

        Ok(restored)
    }

    async fn commit(&self, key: &str, facts: Vec<Fact>) -> Result<CommitReceipt> {
        self.commit_projected(key, facts, None).await
    }

    async fn resolve(&self, key: &str) -> Result<Option<CommitReceipt>> {
        let row = sqlx::query("SELECT commit_seq,facts_json FROM commits WHERE command_key=?")
            .bind(key)
            .fetch_optional(self.pool())
            .await
            .map_err(db_error)?;
        let Some(row) = row else { return Ok(None) };
        Ok(Some(CommitReceipt {
            sequence: row.get::<i64, _>(0) as u64,
            facts: crate::storage::conversation::facts::unpack(
                self.pool(),
                serde_json::from_str(row.get::<&str, _>(1)).map_err(db_error)?,
            )
            .await
            .map_err(db_error)?,
        }))
    }
    async fn close(&self) -> Result<()> {
        let _serial = self.serial.lock().await;
        self.stop.cancel();
        if let Some(worker) = self.worker.lock().await.take() {
            worker.await.map_err(db_error)?;
        }
        self.opened.store(false, Ordering::Release);
        let mut ownership = self.ownership.lock();
        if let Some(file) = ownership.as_ref() {
            // Explicitly release the lease before acknowledging shutdown. A
            // concurrent fork can temporarily inherit the file description.
            FileExt::unlock(file).map_err(db_error)?;
        }
        ownership.take();
        Ok(())
    }
}

impl Drop for SqliteAgentJournal {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}
