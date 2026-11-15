use crate::application::CoreService;
use anyhow::{Context, anyhow, bail};
use dolores_infra::database::model::{
    ConversationData, DEFAULT_PROJECT_ID, ModelData, ProjectData, SessionData, Table,
};
use dolores_infra::domain::request::{
    CreateSessionContext, CreateSessionReq, ProjectContext, QuerySessionReq, SendInputReq,
    UpdateSessionReq,
};
use dolores_infra::domain::response::{AgentLiveStatus, CoreSessionSummary};
use dolores_infra::events::notify::{ServiceNotification, service_notify};
use dolores_infra::model::{ModelProfile, merge_additional_params, normalize_additional_params};
use dolores_infra::session::{SessionProjectAssignment, create_or_open_session};
use dolores_infra::utils::AsPosixPath;
use rig_core::message::UserContent;

impl CoreService {
    pub async fn create_project(
        &self,
        name: String,
        root_path: std::path::PathBuf,
    ) -> anyhow::Result<ProjectData> {
        let name = name.trim();
        if name.is_empty() {
            bail!("project name cannot be empty");
        }
        if name.chars().count() > 120 {
            bail!("project name cannot exceed 120 characters");
        }
        let metadata = tokio::fs::metadata(&root_path)
            .await
            .with_context(|| format!("failed to inspect project root {}", root_path.display()))?;
        if !metadata.is_dir() {
            bail!("project root is not a directory: {}", root_path.display());
        }
        let normalized_root = root_path.as_posix_path();
        if self
            .get_projects()
            .await?
            .into_iter()
            .filter_map(|project| project.root_path)
            .any(|existing| existing.eq_ignore_ascii_case(&normalized_root))
        {
            bail!("a project already uses this root directory");
        }
        let now = chrono::Utc::now();
        let project = ProjectData {
            id: uuid::Uuid::now_v7().to_string(),
            name: name.to_string(),
            root_path: Some(normalized_root),
            extra_data: Default::default(),
            created_at: now,
            updated_at: now,
        };
        project.upsert(self.ctx.data_home().db_pool()).await?;
        service_notify(ServiceNotification::session_list_changed());
        Ok(project)
    }

    pub async fn create_session(
        &self,
        req: CreateSessionReq,
    ) -> anyhow::Result<CoreSessionSummary> {
        self.create_session_bound(req, None).await
    }

    pub async fn create_session_bound(
        &self,
        req: CreateSessionReq,
        command: Option<dolores_infra::session::SessionCreationCommand>,
    ) -> anyhow::Result<CoreSessionSummary> {
        let _admission = self
            .input_admission(
                command
                    .as_ref()
                    .map(|c| format!("create:{}", c.key))
                    .unwrap_or_else(|| uuid::Uuid::now_v7().to_string()),
            )
            .await;
        if let Some(command) = &command {
            let existing = dolores_infra::session::SessionCreationCommand::lookup(
                self.ctx.data_home().db_pool(),
                &command.key,
            )
            .await?;
            if let Some((fingerprint, session_id)) = existing {
                if fingerprint != command.fingerprint {
                    bail!("command key was reused for a different session request");
                }
                let ready: bool = sqlx::query_scalar(
                    "SELECT phase='ready' FROM session_creation_intents WHERE command_key=?",
                )
                .bind(&command.key)
                .fetch_one(self.ctx.data_home().db_pool())
                .await?;
                if ready {
                    if let Some(input) = req.user_input {
                        self.send_input(SendInputReq {
                            input_source: req.input_source,
                            session_id: session_id.clone(),
                            user_input: input,
                            command_key: Some(command.key.clone()),
                            run_id: None,
                        })
                        .await?;
                    }
                    return self.get_session(&session_id).await;
                }
            }
        }
        if let Some(command) = &command {
            command
                .reserve_input(self.ctx.data_home(), &req.user_input, &req.input_source)
                .await?;
        }
        let CreateSessionReq {
            input_source,
            user_input,
            workspace_dir,
            session_context,
        } = req;
        let name = user_input.as_ref().map(|content| {
            if let Some(UserContent::Text(t)) = content.first() {
                let name = t.text.chars().take(25).collect::<String>();
                return name;
            }
            chrono::Local::now().to_string()
        });
        let (workspace_dir, project) = self
            .prepare_session_project(session_context, workspace_dir)
            .await?;
        service_notify(ServiceNotification::SessionCreate);
        let (handle, sess) = match &command {
            Some(command) => {
                dolores_infra::session::create_session_for_command(
                    workspace_dir,
                    Some(project),
                    name,
                    &self.ctx,
                    command,
                )
                .await?
            }
            None => {
                create_or_open_session(None, workspace_dir, Some(project), name, &self.ctx).await?
            }
        };
        if let Some(msg) = user_input {
            handle
                .submit(
                    dolores_core::agent::InputSubmission {
                        source: input_source,
                        origin: Default::default(),
                        effect: Default::default(),
                        content: msg,
                        command_key: command
                            .as_ref()
                            .map(|c| c.key.clone())
                            .unwrap_or_else(dolores_core::agent::new_id),
                    },
                    None,
                )
                .await?;
        }
        if let Some(command) = &command {
            command.publish_ready(self.ctx.data_home()).await?;
        }
        let id = sess.session_id().to_string();
        service_notify(ServiceNotification::session_changed(id.as_str()));
        let sess_data =
            SessionData::find_by_id(self.ctx.data_home().db_pool(), id.as_str()).await?;
        Ok(CoreSessionSummary {
            session: sess_data,
            agent_live_status: AgentLiveStatus::Alive,
        })
    }

    pub async fn get_projects(&self) -> anyhow::Result<Vec<ProjectData>> {
        ProjectData::all(self.ctx.data_home().db_pool()).await
    }

    async fn prepare_session_project(
        &self,
        session_context: Option<CreateSessionContext>,
        workspace_dir: Option<std::path::PathBuf>,
    ) -> anyhow::Result<(Option<std::path::PathBuf>, SessionProjectAssignment)> {
        let project = session_context.and_then(|context| context.project);
        match project {
            None => Ok((
                workspace_dir,
                SessionProjectAssignment {
                    project_id: DEFAULT_PROJECT_ID.to_string(),
                    project_to_create: None,
                },
            )),
            Some(ProjectContext::Existing { project_id }) => {
                let project_id = project_id.trim();
                if project_id.is_empty() {
                    bail!("project id cannot be empty");
                }
                let project = ProjectData::find_by_id(self.ctx.data_home().db_pool(), project_id)
                    .await
                    .with_context(|| format!("project does not exist: {project_id}"))?;
                anyhow::ensure!(
                    project
                        .extra_data
                        .get("archived")
                        .and_then(serde_json::Value::as_bool)
                        != Some(true),
                    "project is archived"
                );
                let workspace_dir = workspace_dir.or_else(|| project.root_path.map(Into::into));
                Ok((
                    workspace_dir,
                    SessionProjectAssignment {
                        project_id: project.id,
                        project_to_create: None,
                    },
                ))
            }
            Some(ProjectContext::Draft { name, root_path }) => {
                let name = name.trim();
                if name.is_empty() {
                    bail!("project name cannot be empty");
                }
                if name.chars().count() > 120 {
                    bail!("project name cannot exceed 120 characters");
                }
                let metadata = tokio::fs::metadata(&root_path).await.with_context(|| {
                    format!("failed to inspect project root {}", root_path.display())
                })?;
                if !metadata.is_dir() {
                    bail!("project root is not a directory: {}", root_path.display());
                }
                let now = chrono::Utc::now();
                let project = ProjectData {
                    id: uuid::Uuid::now_v7().to_string(),
                    name: name.to_string(),
                    root_path: Some(root_path.as_posix_path()),
                    extra_data: Default::default(),
                    created_at: now,
                    updated_at: now,
                };
                Ok((
                    workspace_dir.or(Some(root_path)),
                    SessionProjectAssignment {
                        project_id: project.id.clone(),
                        project_to_create: Some(project),
                    },
                ))
            }
        }
    }

    pub async fn get_session(&self, session_id: &str) -> anyhow::Result<CoreSessionSummary> {
        let sess = SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        let status = self
            .ctx
            .agent_manager()
            .get(session_id)
            .filter(|handle| handle.alive())
            .map(|_| AgentLiveStatus::Alive)
            .unwrap_or(AgentLiveStatus::Dead);
        Ok(CoreSessionSummary {
            session: sess,
            agent_live_status: status,
        })
    }

    /// 根据条件查分页询回话列表，比如主页的回话展示的是主Agent的，但是还是Subagent
    pub async fn get_sessions(
        &self,
        req: QuerySessionReq,
    ) -> anyhow::Result<Vec<CoreSessionSummary>> {
        let sessions = SessionData::query(self.ctx.data_home().db_pool(), req).await?;
        Ok(sessions
            .into_iter()
            .map(|session| {
                let agent_live_status = if self
                    .ctx
                    .agent_manager()
                    .get(&session.id)
                    .map(|handle| handle.alive())
                    .unwrap_or(false)
                {
                    AgentLiveStatus::Alive
                } else {
                    AgentLiveStatus::Dead
                };
                CoreSessionSummary {
                    session,
                    agent_live_status,
                }
            })
            .collect())
    }

    pub async fn send_input(
        &self,
        req: SendInputReq,
    ) -> anyhow::Result<dolores_core::agent::InputReceipt> {
        let _admission = self
            .input_admission(format!("session:{}", req.session_id))
            .await;
        if let Some(source) = &req.input_source {
            if source.format == "dolores.user_document" {
                if let Some(expected) = source.value["configurationRevision"].as_i64() {
                    anyhow::ensure!(
                        self.agent_configuration(&req.session_id).await?.revision == expected,
                        "configuration_revision_conflict"
                    );
                }
            }
        }
        let input = dolores_core::agent::InputSubmission {
            source: req.input_source,
            origin: Default::default(),
            effect: Default::default(),
            command_key: req.command_key.unwrap_or_else(dolores_core::agent::new_id),
            content: req.user_input,
        };
        if let Some(handle) = self.ctx.agent_manager().get(req.session_id.as_str()) {
            return handle.submit(input, req.run_id.as_deref()).await;
        }
        service_notify(ServiceNotification::AgentStartupStarted(
            req.session_id.clone(),
        ));
        let (handle, sess) =
            create_or_open_session(Some(req.session_id), None, None, None, &self.ctx).await?;
        let receipt = handle.submit(input, req.run_id.as_deref()).await?;
        service_notify(ServiceNotification::session_changed(sess.session_id()));
        Ok(receipt)
    }

    pub async fn input_receipt(
        &self,
        session_id: &str,
        command_key: &str,
    ) -> anyhow::Result<Option<dolores_core::agent::InputReceipt>> {
        match self.ctx.agent_manager().get(session_id) {
            Some(handle) => Ok(handle.input_receipt(command_key).await?),
            None => {
                SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
                let store = self.ctx.data_home().open_session(session_id).await?;
                Ok(
                    dolores_infra::agent::journal::SqliteAgentJournal::lookup_input(
                        &store,
                        command_key,
                    )
                    .await?
                    .map(|(receipt, _, _)| receipt),
                )
            }
        }
    }
    pub async fn resolve_input(
        &self,
        session_id: Option<&str>,
        command_key: &str,
    ) -> anyhow::Result<Option<serde_json::Value>> {
        let session_id = match session_id {
            Some(id) => id.to_string(),
            None => match dolores_infra::session::SessionCreationCommand::lookup(
                self.ctx.data_home().db_pool(),
                command_key,
            )
            .await?
            {
                Some((_, id)) => id,
                None => return Ok(None),
            },
        };
        SessionData::find_by_id(self.ctx.data_home().db_pool(), &session_id).await?;
        let session = self.ctx.data_home().open_session(&session_id).await?;
        Ok(dolores_infra::agent::journal::SqliteAgentJournal::lookup_input(&session, command_key).await?.map(|(receipt,status,reason)| serde_json::json!({"sessionId":session_id,"receipt":receipt,"status":status,"reason":reason})))
    }
    pub fn run_snapshot(&self, session_id: &str) -> Option<dolores_core::agent::RunSnapshot> {
        self.ctx
            .agent_manager()
            .get(session_id)
            .and_then(|handle| handle.current_run())
            .map(|run| run.snapshot())
    }
    pub fn interrupt_run(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> anyhow::Result<dolores_core::agent::StopReceipt> {
        self.ctx
            .agent_manager()
            .get(session_id)
            .ok_or_else(|| anyhow!("agent is not open"))?
            .interrupt_run(run_id)
    }

    pub async fn update_session(&self, req: UpdateSessionReq) -> anyhow::Result<SessionData> {
        dolores_infra::info!("{:?}", req);
        let mut sess =
            SessionData::find_by_id(self.ctx.data_home().db_pool(), req.session_id.as_str())
                .await?;
        if req.current_model_id.is_some() && req.current_model_id != sess.current_model_id {
            bail!("model settings require a configuration revision");
        }
        sess.name = req.name;
        sess.upsert(self.ctx.data_home().db_pool()).await?;
        service_notify(ServiceNotification::session_changed(&sess.id));
        Ok(sess)
    }

    pub async fn update_session_model_settings(
        &self,
        session_id: &str,
        model_id: &str,
        model_additional_params: serde_json::Value,
        expected_revision: i64,
    ) -> anyhow::Result<SessionData> {
        let _admission = self.input_admission(format!("session:{session_id}")).await;
        if session_id.trim().is_empty() {
            return Err(anyhow!("session id is required"));
        }
        if model_id.trim().is_empty() {
            return Err(anyhow!("model id is required"));
        }

        let pool = self.ctx.data_home().db_pool();
        let preparing:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM session_creation_intents WHERE session_id=? AND phase<>'ready')").bind(session_id).fetch_one(pool).await?;
        anyhow::ensure!(!preparing, "session_initializing");

        let model = ModelData::find_by_id(pool, model_id.trim()).await?;
        let mut session = SessionData::find_by_id(pool, session_id.trim()).await?;
        session.current_model_id = Some(model.id.clone());
        session.extra_data.model_additional_params =
            normalize_additional_params(&model.additional_params_schema, &model_additional_params);
        let profile = ModelProfile::new(
            model.id.clone(),
            model.capabilities.clone(),
            model.max_context_tokens,
            model.max_completion_tokens,
            model.max_parallel_tool_calls,
            model.temperature,
            model.max_retries,
            merge_additional_params(
                &model.default_additional_params,
                &session.extra_data.model_additional_params,
            ),
        )?;
        let _ = profile; // Validate before publishing. Each next request reads the committed configuration.
        let store = self.ctx.data_home().open_session(session_id).await?;
        dolores_infra::storage::conversation::configuration::seal(
            store.conversation_pool(),
            &session,
            &model.id,
        )
        .await?;
        let updated = dolores_infra::storage::conversation::configuration::update(
            store.conversation_pool(),
            expected_revision,
            dolores_infra::storage::conversation::configuration::ExecutionSettings {
                model_id: model.id.clone(),
                model_parameters: session.extra_data.model_additional_params.clone(),
            },
        )
        .await?;
        session.project_id = updated.binding.project_id;
        session.workspace_path = updated.binding.workspace.canonical_path;
        session.workspace_kind =
            serde_json::from_value(serde_json::json!(updated.binding.workspace.kind))?;
        session.upsert(pool).await?;

        service_notify(ServiceNotification::session_changed(session_id.trim()));
        Ok(session)
    }

    pub async fn interrupt_session(&self, session_id: &str) -> anyhow::Result<()> {
        dolores_infra::info!("interrupt_session: {}", session_id);
        let handle = self
            .ctx
            .agent_manager()
            .get(session_id)
            .ok_or_else(|| anyhow!("No active agent for session: {session_id}"))?;
        handle.interrupt().await?;
        service_notify(ServiceNotification::session_changed(session_id));
        Ok(())
    }

    pub async fn stop_session(&self, session_id: &str) -> anyhow::Result<()> {
        dolores_infra::info!("stop_session: {}", session_id);
        let stop_result = if self.ctx.agent_manager().get(session_id).is_some() {
            self.ctx.agent_manager().stop(session_id).await
        } else {
            Ok(())
        };
        service_notify(ServiceNotification::session_changed(session_id));
        if let Err(error) = stop_result {
            dolores_infra::error!("failed to stop session agent: {error:?}");
            return Err(error.context("failed to stop session agent"));
        }
        Ok(())
    }

    pub async fn truncate_session(
        &self,
        session_id: &str,
        start_id: i64,
        expected_revision: Option<i64>,
        command_key: Option<String>,
    ) -> anyhow::Result<Vec<ConversationData>> {
        let _admission = self.input_admission(format!("session:{session_id}")).await;
        if let Some(handle) = self.ctx.agent_manager().get(session_id) {
            handle.stop().await?;
        }
        let sess_store = self.ctx.data_home().open_session(session_id).await?;
        dolores_infra::agent::journal::SqliteAgentJournal::truncate(
            sess_store,
            start_id,
            expected_revision,
            command_key,
        )
        .await
    }
}
