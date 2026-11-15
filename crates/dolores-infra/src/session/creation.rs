//! Recoverable session creation spans a global route and one local database.
use super::SessionCreationCommand;
use crate::{
    database::model::{ProjectData, SessionData},
    storage::DataHome,
};
use anyhow::{Result, ensure};
use rig_core::message::UserContent;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(crate) struct CreationPlan {
    pub session: SessionData,
    pub project: Option<ProjectData>,
}
impl SessionCreationCommand {
    pub async fn reserve_input(
        &self,
        home: &DataHome,
        input: &Option<Vec<UserContent>>,
        source: &Option<dolores_core::agent::InputSource>,
    ) -> Result<String> {
        if let Some((fingerprint, id)) = Self::lookup(home.db_pool(), &self.key).await? {
            ensure!(
                fingerprint == self.fingerprint,
                "creation command key reused with different content"
            );
            return Ok(id);
        }
        let directory = home.root().join("input-preparations");
        tokio::fs::create_dir_all(&directory).await?;
        let prepared = serde_json::to_vec(
            &serde_json::json!({"commandKey":self.key,"content":input,"source":source}),
        )?;
        let hash = blake3::hash(&prepared).to_hex().to_string();
        let file = tempfile::NamedTempFile::new_in(&directory)?;
        tokio::fs::write(file.path(), &prepared).await?;
        file.as_file().sync_all()?;
        match file.persist_noclobber(directory.join(&hash)) {
            Ok(_) => {}
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.error.into()),
        }
        let input_json = serde_json::to_string(&serde_json::json!({"preparedFile":hash}))?;
        let candidate = uuid::Uuid::now_v7().to_string();
        sqlx::query("INSERT INTO session_creation_intents(command_key,fingerprint,session_id,input_json,phase) VALUES(?,?,?,?,'reserved') ON CONFLICT(command_key) DO NOTHING").bind(&self.key).bind(&self.fingerprint).bind(candidate).bind(input_json).execute(home.db_pool()).await?;
        let (fingerprint, id): (String, String) = sqlx::query_as(
            "SELECT fingerprint,session_id FROM session_creation_intents WHERE command_key=?",
        )
        .bind(&self.key)
        .fetch_one(home.db_pool())
        .await?;
        ensure!(
            fingerprint == self.fingerprint,
            "creation command key reused with different content"
        );
        Ok(id)
    }
    pub(crate) async fn plan(&self, home: &DataHome) -> Result<Option<CreationPlan>> {
        let raw: Option<String> = sqlx::query_scalar(
            "SELECT plan_json FROM session_creation_intents WHERE command_key=?",
        )
        .bind(&self.key)
        .fetch_one(home.db_pool())
        .await?;
        raw.map(|v| Ok(serde_json::from_str(&v)?)).transpose()
    }
    pub(crate) async fn save_plan(&self, home: &DataHome, plan: &CreationPlan) -> Result<()> {
        sqlx::query("UPDATE session_creation_intents SET plan_json=? WHERE command_key=? AND plan_json IS NULL").bind(serde_json::to_string(plan)?).bind(&self.key).execute(home.db_pool()).await?;
        Ok(())
    }
    pub async fn prepared_input(
        &self,
        home: &DataHome,
    ) -> Result<
        Option<(
            Option<Vec<UserContent>>,
            Option<dolores_core::agent::InputSource>,
        )>,
    > {
        let raw:Option<String>=sqlx::query_scalar("SELECT input_json FROM session_creation_intents WHERE command_key=? AND phase<>'ready'").bind(&self.key).fetch_optional(home.db_pool()).await?;
        let Some(raw) = raw else { return Ok(None) };
        let mut value: serde_json::Value = serde_json::from_str(&raw)?;
        if let Some(id) = value["preparedFile"].as_str() {
            ensure!(
                id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid prepared input file"
            );
            let data = tokio::fs::read(home.root().join("input-preparations").join(id)).await?;
            ensure!(
                blake3::hash(&data).to_hex().as_str() == id,
                "prepared input is corrupt"
            );
            value = serde_json::from_slice(&data)?;
        }
        Ok(Some(if value.is_object() {
            (
                serde_json::from_value(value["content"].clone())?,
                serde_json::from_value(value["source"].clone())?,
            )
        } else {
            (serde_json::from_value(value)?, None)
        }))
    }
    pub async fn publish_ready(&self, home: &DataHome) -> Result<()> {
        let mut tx = home.db_pool().begin().await?;
        let input: String = sqlx::query_scalar(
            "SELECT input_json FROM session_creation_intents WHERE command_key=?",
        )
        .bind(&self.key)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query("UPDATE session_creation_intents SET phase='ready',input_json='null',plan_json=NULL WHERE command_key=?")
            .bind(&self.key)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        if let Some(hash) =
            serde_json::from_str::<serde_json::Value>(&input)?["preparedFile"].as_str()
        {
            // Multiple intents can share the content-addressed preparation.
            let referenced:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM session_creation_intents WHERE phase<>'ready' AND json_extract(input_json,'$.preparedFile')=?)").bind(hash).fetch_one(home.db_pool()).await?;
            if !referenced {
                let _ =
                    tokio::fs::remove_file(home.root().join("input-preparations").join(hash)).await;
            }
        }
        Ok(())
    }
}
impl DataHome {
    /// Finish filesystem/routing work and preserve the initial input after a
    /// crash. This path never starts an agent, model or external tool.
    pub(crate) async fn recover_creations(&self) -> Result<()> {
        use dolores_core::agent::{journal::*, *};
        let pending:Vec<(String,String,String,Option<String>,String)>=sqlx::query_as("SELECT command_key,fingerprint,session_id,plan_json,input_json FROM session_creation_intents WHERE phase<>'ready'").fetch_all(self.db_pool()).await?;
        for (key, fingerprint, id, plan, input) in pending {
            let Some(plan) = plan else { continue };
            let result = async {
                let plan: CreationPlan = serde_json::from_str(&plan)?;
                ensure!(plan.session.id == id, "creation plan identity mismatch");
                if matches!(
                    plan.session.workspace_kind,
                    crate::database::model::WorkspaceKind::Managed
                ) {
                    tokio::fs::create_dir_all(&plan.session.workspace_path).await?;
                }
                let store =
                    crate::storage::SessionStore::open(id.clone(), &plan.session.session_dir, None)
                        .await?;
                if let Some(model_id) = &plan.session.current_model_id {
                    crate::storage::conversation::configuration::seal(
                        store.conversation_pool(),
                        &plan.session,
                        model_id,
                    )
                    .await?;
                }
                let command = SessionCreationCommand {
                    execution: None,
                    key: key.clone(),
                    fingerprint,
                };
                super::persistence::insert_with_command(
                    self.db_pool(),
                    &plan.session,
                    plan.project.as_ref(),
                    Some(&command),
                )
                .await?;
                let mut saved: serde_json::Value = serde_json::from_str(&input)?;
                if let Some(hash) = saved["preparedFile"].as_str() {
                    ensure!(
                        hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit()),
                        "invalid prepared input file"
                    );
                    let bytes =
                        tokio::fs::read(self.root().join("input-preparations").join(hash)).await?;
                    ensure!(
                        blake3::hash(&bytes).to_hex().as_str() == hash,
                        "prepared input is corrupt"
                    );
                    saved = serde_json::from_slice(&bytes)?;
                }
                let source = if saved.is_object() {
                    serde_json::from_value(saved["source"].clone())?
                } else {
                    None
                };
                let input: Option<Vec<UserContent>> =
                    serde_json::from_value(if saved.is_object() {
                        saved["content"].clone()
                    } else {
                        saved
                    })?;
                if let Some(content) = input {
                    if crate::agent::journal::SqliteAgentJournal::lookup_input(&store, &key)
                        .await?
                        .is_none()
                    {
                        let journal =
                            crate::agent::journal::SqliteAgentJournal::new(store.clone(), None);
                        journal.open(&id).await?;
                        let run = uuid::Uuid::new_v5(
                            &uuid::Uuid::NAMESPACE_URL,
                            format!("dolores:creation-run:{id}").as_bytes(),
                        )
                        .to_string();
                        let submission = InputSubmission {
                            source: source.clone(),
                            origin: Default::default(),
                            effect: Default::default(),
                            content: content.clone(),
                            command_key: key.clone(),
                        };
                        let prepared = crate::agent::input_preparer::AgentInputPreparer::new(
                            store.private_dir().clone(),
                            store.root(),
                        )
                        .prepare(content, &run)
                        .await?;
                        let receipt = InputReceipt {
                            origin: Default::default(),
                            effect: Default::default(),
                            input_id: if source.is_some() {
                                key.clone()
                            } else {
                                uuid::Uuid::new_v5(
                                    &uuid::Uuid::NAMESPACE_URL,
                                    format!("dolores:creation-input:{id}").as_bytes(),
                                )
                                .to_string()
                            },
                            run_id: run.clone(),
                            command_key: key.clone(),
                            fingerprint: submission.fingerprint(),
                            sequence: 0,
                        };
                        journal
                            .commit(
                                &format!("input:{key}"),
                                vec![
                                    Fact::RunQueued { run_id: run },
                                    Fact::InputAccepted {
                                        source: source.clone(),
                                        receipt,
                                        message: rig_core::message::Message::User {
                                            content: prepared,
                                        },
                                    },
                                ],
                            )
                            .await?;
                        journal.close().await?;
                    }
                }
                command.publish_ready(self).await?;
                store.close_pools().await;
                Ok::<_, anyhow::Error>(())
            }
            .await;
            if let Err(error) = result {
                crate::warn!("session creation remains recoverable for {id}: {error:#}");
            }
        }
        let directory = self.root().join("input-preparations");
        if let Ok(mut entries) = tokio::fs::read_dir(directory).await {
            let active:Vec<String>=sqlx::query_scalar("SELECT json_extract(input_json,'$.preparedFile') FROM session_creation_intents WHERE phase<>'ready' AND json_extract(input_json,'$.preparedFile') IS NOT NULL").fetch_all(self.db_pool()).await?;
            while let Some(entry) = entries.next_entry().await? {
                if !active.iter().any(|id| entry.file_name() == id.as_str())
                    && entry
                        .metadata()
                        .await?
                        .modified()?
                        .elapsed()
                        .is_ok_and(|age| age.as_secs() > 48 * 3600)
                {
                    let _ = tokio::fs::remove_file(entry.path()).await;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::model::{AgentKind, DEFAULT_PROJECT_ID, SessionStatus, WorkspaceKind};
    #[tokio::test]
    async fn crash_before_first_input_resumes_the_same_session_without_starting_a_model() {
        let temp = tempfile::tempdir().unwrap();
        let home = DataHome::open(temp.path()).await.unwrap();
        let command = SessionCreationCommand {
            execution: None,
            key: "creation".into(),
            fingerprint: "request".into(),
        };
        let content = Some(vec![UserContent::text("initial request")]);
        let id = command.reserve_input(&home, &content, &None).await.unwrap();
        assert_eq!(
            command.reserve_input(&home, &content, &None).await.unwrap(),
            id
        );
        let now = chrono::Utc::now();
        let directory = home.sessions_dir().join(&id);
        let plan = CreationPlan {
            project: None,
            session: SessionData {
                id: id.clone(),
                name: "test".into(),
                agent_kind: AgentKind::Main,
                parent_id: None,
                current_model_id: None,
                project_id: DEFAULT_PROJECT_ID.into(),
                workspace_path: home
                    .workspaces_dir()
                    .join(&id)
                    .to_string_lossy()
                    .into_owned(),
                workspace_kind: WorkspaceKind::Managed,
                session_dir: directory.to_string_lossy().into_owned(),
                status: SessionStatus::Ready,
                extra_data: Default::default(),
                conversation_path: directory
                    .join("conversation.db")
                    .to_string_lossy()
                    .into_owned(),
                latest_usage_json: None,
                created_at: now,
                updated_at: now,
            },
        };
        command.save_plan(&home, &plan).await.unwrap();
        assert!(
            SessionData::query(home.db_pool(), Default::default())
                .await
                .unwrap()
                .is_empty()
        );
        home.prepare_conversations().await.unwrap();
        home.prepare_conversations().await.unwrap();
        let staging:(String,Option<String>)=sqlx::query_as("SELECT input_json,plan_json FROM session_creation_intents WHERE command_key='creation'").fetch_one(home.db_pool()).await.unwrap();
        assert_eq!(staging, ("null".into(), None));
        let sessions = SessionData::query(home.db_pool(), Default::default())
            .await
            .unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, id);
        let store = home.open_session(&id).await.unwrap();
        let receipt = crate::agent::journal::SqliteAgentJournal::lookup_input(&store, "creation")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(receipt.1, "not_applied");
        assert_eq!(receipt.2.as_deref(), Some("process_lost"));
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE source_kind='user_input'")
                .fetch_one(store.read_pool())
                .await
                .unwrap();
        assert_eq!(count, 1);
        let works: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM work_records")
            .fetch_one(store.read_pool())
            .await
            .unwrap();
        assert_eq!(works, 0);
    }
}
