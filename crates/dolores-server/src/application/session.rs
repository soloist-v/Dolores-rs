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
use dolores_infra::model::{
    ModelProfile, create_completion_model, merge_additional_params, normalize_additional_params,
};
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
        dolores_infra::info!("{:?}", req);
        let CreateSessionReq {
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
        let (handle, sess) =
            create_or_open_session(None, workspace_dir, Some(project), name, &self.ctx).await?;
        if let Some(msg) = user_input {
            if let Err(_) = handle.try_send_input(msg.into_iter().collect()) {
                dolores_infra::error!("error sending user input");
            }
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

    pub async fn send_input(&self, req: SendInputReq) -> anyhow::Result<()> {
        dolores_infra::info!("{:?}", req);
        if let Some(handle) = self.ctx.agent_manager().get(req.session_id.as_str()) {
            if let Err(e) = handle.try_send_input(req.user_input) {
                dolores_infra::error!("error sending user input: {:?}", e);
                return Err(anyhow::anyhow!("error sending user input"));
            }
            return Ok(());
        }
        let name = req.user_input.first().map(|content| {
            if let UserContent::Text(t) = content {
                let name = t.text.chars().take(25).collect::<String>();
                return name;
            }
            chrono::Local::now().to_string()
        });
        service_notify(ServiceNotification::AgentStartupStarted(
            req.session_id.clone(),
        ));
        let (handle, sess) =
            create_or_open_session(Some(req.session_id), None, None, name, &self.ctx).await?;
        if let Err(e) = handle.try_send_input(req.user_input) {
            dolores_infra::error!("error sending user input: {e:?}");
            return Err(anyhow!("error sending user input"));
        }
        service_notify(ServiceNotification::session_changed(sess.session_id()));
        Ok(())
    }

    pub async fn update_session(&self, req: UpdateSessionReq) -> anyhow::Result<SessionData> {
        dolores_infra::info!("{:?}", req);
        let mut sess =
            SessionData::find_by_id(self.ctx.data_home().db_pool(), req.session_id.as_str())
                .await?;
        let update_model = sess.current_model_id == req.current_model_id;
        sess.name = req.name;
        sess.current_model_id = req.current_model_id;
        sess.upsert(self.ctx.data_home().db_pool()).await?;
        service_notify(ServiceNotification::session_changed(&sess.id));
        if update_model {
            let model = sess.get_model(self.ctx.data_home().db_pool()).await?;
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
                    &sess.extra_data.model_additional_params,
                ),
            )?;
            let provider = model.get_provider(self.ctx.data_home().db_pool()).await?;
            let model = create_completion_model(
                model.api_protocol,
                provider.base_url,
                provider.key,
                model.api_model,
            )?;
            if let Some(handle) = self.ctx.agent_manager().get(req.session_id.as_str()) {
                handle.set_model(model, profile).await?;
            }
        }
        Ok(sess)
    }

    pub async fn update_session_model_settings(
        &self,
        session_id: &str,
        model_id: &str,
        model_additional_params: serde_json::Value,
    ) -> anyhow::Result<SessionData> {
        if session_id.trim().is_empty() {
            return Err(anyhow!("session id is required"));
        }
        if model_id.trim().is_empty() {
            return Err(anyhow!("model id is required"));
        }

        let pool = self.ctx.data_home().db_pool();
        let model = ModelData::find_by_id(pool, model_id.trim()).await?;
        let mut session = SessionData::find_by_id(pool, session_id.trim()).await?;
        session.current_model_id = Some(model.id.clone());
        session.extra_data.model_additional_params =
            normalize_additional_params(&model.additional_params_schema, &model_additional_params);
        session.upsert(pool).await?;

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
        let provider = model.get_provider(pool).await?;
        let completion_model = create_completion_model(
            model.api_protocol,
            provider.base_url,
            provider.key,
            model.api_model,
        )?;
        if let Some(handle) = self.ctx.agent_manager().get(session_id.trim()) {
            handle.set_model(completion_model, profile).await?;
        }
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
    ) -> anyhow::Result<Vec<ConversationData>> {
        let sess_store = self.ctx.data_home().open_session(session_id).await?;
        let res = ConversationData::truncate_last(sess_store.conversation_pool(), start_id).await?;
        let handle = match self.ctx.agent_manager().get(session_id) {
            None => {
                dolores_infra::info!("No active agent for session: {session_id}");
                return Ok(res);
            }
            Some(a) => a,
        };
        match handle.reload_context().await {
            Ok(_) => {
                dolores_infra::info!("session reload context");
            }
            Err(e) => {
                dolores_infra::error!("error reload context: {}", e);
                return Err(anyhow!("error reload context: {}", e));
            }
        }
        Ok(res)
    }
}
