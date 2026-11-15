mod creation;
pub mod persistence;
pub mod resource;
use crate::agent::factory::create_agent;
use crate::agent::manager::AgentHandle;
use crate::database::model::{
    AgentKind, DEFAULT_PROJECT_ID, ProjectData, RuleData, SessionData, SessionStatus, Table,
    WorkspaceKind,
};
use crate::global::GlobalContext;
use crate::session::persistence::insert_with_command;
use crate::storage::SessionStore;
use crate::tools::toolset::{ToolSet, ToolSetBuilder};
use crate::utils::AsPosixPath;
use std::path::PathBuf;

pub struct SessionProjectAssignment {
    pub project_id: String,
    pub project_to_create: Option<ProjectData>,
}

pub struct SessionCreationCommand {
    pub execution: Option<crate::storage::conversation::configuration::ExecutionSettings>,
    pub key: String,
    pub fingerprint: String,
}
impl SessionCreationCommand {
    pub async fn lookup(
        pool: &sqlx::SqlitePool,
        key: &str,
    ) -> anyhow::Result<Option<(String, String)>> {
        sqlx::query("CREATE TABLE IF NOT EXISTS session_creation_commands(command_key TEXT PRIMARY KEY, fingerprint TEXT NOT NULL, session_id TEXT NOT NULL)").execute(pool).await?;
        Ok(sqlx::query_as(
            "SELECT fingerprint,session_id FROM session_creation_commands WHERE command_key=?",
        )
        .bind(key)
        .fetch_optional(pool)
        .await?)
    }
}

pub async fn create_session_for_command(
    workspace: Option<PathBuf>,
    project: Option<SessionProjectAssignment>,
    name: Option<String>,
    ctx: &GlobalContext,
    command: &SessionCreationCommand,
) -> crate::Result<(AgentHandle, SessionStore)> {
    create_or_open_bound(None, workspace, project, name, ctx, Some(command)).await
}

pub async fn create_or_open_session(
    session_id: Option<String>,
    workspace: Option<PathBuf>,
    project: Option<SessionProjectAssignment>,
    name: Option<String>,
    ctx: &GlobalContext,
) -> crate::Result<(AgentHandle, SessionStore)> {
    create_or_open_bound(session_id, workspace, project, name, ctx, None).await
}

async fn create_or_open_bound(
    session_id: Option<String>,
    workspace: Option<PathBuf>,
    project: Option<SessionProjectAssignment>,
    name: Option<String>,
    ctx: &GlobalContext,
    command: Option<&SessionCreationCommand>,
) -> crate::Result<(AgentHandle, SessionStore)> {
    let (mut sess_data, sess_store) = match session_id {
        None => {
            let id = if let Some(command) = command {
                command.reserve_input(ctx.data_home(), &None, &None).await?
            } else {
                crate::storage::session::generate_session_id()
            };
            let plan = if let Some(existing) = if let Some(command) = command {
                command.plan(ctx.data_home()).await?
            } else {
                None
            } {
                existing
            } else {
                let workspace_kind = if workspace.is_some() {
                    WorkspaceKind::External
                } else {
                    WorkspaceKind::Managed
                };
                let workspace =
                    workspace.unwrap_or_else(|| ctx.data_home().workspaces_dir().join(&id));
                let directory = ctx.data_home().sessions_dir().join(&id);
                let now = chrono::Utc::now();
                let mut session = SessionData {
                    id: id.clone(),
                    name: name.unwrap_or_else(|| "New session".into()),
                    agent_kind: AgentKind::Main,
                    parent_id: None,
                    current_model_id: None,
                    project_id: project
                        .as_ref()
                        .map(|p| p.project_id.clone())
                        .unwrap_or_else(|| DEFAULT_PROJECT_ID.into()),
                    workspace_path: workspace.as_posix_path(),
                    workspace_kind,
                    session_dir: directory.as_posix_path(),
                    status: SessionStatus::Ready,
                    extra_data: Default::default(),
                    conversation_path: directory.join("conversation.db").as_posix_path(),
                    latest_usage_json: None,
                    created_at: now,
                    updated_at: now,
                };
                if let Some(execution) = command.and_then(|c| c.execution.as_ref()) {
                    session.current_model_id = Some(execution.model_id.clone());
                    let selected = crate::database::model::ModelData::find_by_id(
                        ctx.data_home().db_pool(),
                        &execution.model_id,
                    )
                    .await?;
                    session.extra_data.model_additional_params =
                        crate::model::normalize_additional_params(
                            &selected.additional_params_schema,
                            &execution.model_parameters,
                        );
                }
                let plan = creation::CreationPlan {
                    session,
                    project: project.and_then(|p| p.project_to_create),
                };
                if let Some(command) = command {
                    command.save_plan(ctx.data_home(), &plan).await?;
                }
                plan
            };
            if matches!(plan.session.workspace_kind, WorkspaceKind::Managed) {
                tokio::fs::create_dir_all(&plan.session.workspace_path).await?;
            }
            let sess_store = ctx.data_home().create_session_with_id(id).await?;
            insert_with_command(
                ctx.data_home().db_pool(),
                &plan.session,
                plan.project.as_ref(),
                command,
            )
            .await?;
            (plan.session, sess_store)
        }
        Some(session_id) => {
            let sess_data =
                SessionData::find_by_id(ctx.data_home().db_pool(), session_id.as_str()).await?;
            anyhow::ensure!(
                sess_data.agent_kind == AgentKind::Main,
                "child agents belong to their original task scope and cannot be reopened as roots"
            );
            let sess_store = ctx.data_home().open_session(session_id.as_str()).await?;
            (sess_data, sess_store)
        }
    };

    let bound = if let Some(value) =
        crate::storage::conversation::configuration::get(sess_store.read_pool()).await?
    {
        value
    } else {
        let selected = crate::model::get_model_default(
            ctx.data_home().db_pool(),
            sess_data.current_model_id.clone(),
            &ctx.data_home().get_config(),
            sess_data.agent_kind,
        )
        .await?;
        crate::storage::conversation::configuration::seal(
            sess_store.conversation_pool(),
            &sess_data,
            &selected.id,
        )
        .await?
    };
    sess_data.workspace_kind =
        serde_json::from_value(serde_json::json!(bound.binding.workspace.kind))?;
    sess_data.project_id = bound.binding.project_id;
    sess_data.workspace_path = bound.binding.workspace.canonical_path;
    sess_data.current_model_id = Some(bound.execution.model_id);
    sess_data.extra_data.model_additional_params = bound.execution.model_parameters;
    sess_data.upsert(ctx.data_home().db_pool()).await?;

    let builder = ToolSetBuilder {
        runtimes: ctx.runtimes(),
        browser: ctx.browser(),
        session_id: sess_data.id.clone(),
        agent_manager: ctx.agent_manager().clone(),
        data_home: ctx.data_home().clone(),
    };
    let toolset = ToolSet::create(builder).await?;
    let mut rules: Vec<String> = RuleData::all(ctx.data_home().db_pool())
        .await?
        .into_iter()
        .map(|rule| rule.rule)
        .collect();
    rules.extend(crate::config::builtin_agent_rules());
    let agent = create_agent(
        crate::config::DEFAULT_SYSTEM_PROMPT.to_string(),
        crate::config::IDENTITY.to_string(),
        rules,
        sess_data.clone(),
        ctx.data_home(),
        ctx.agent_manager(),
        toolset,
        true,
    )
    .await?;
    let handle = ctx.agent_manager().spawn(agent, None)?;
    Ok((handle, sess_store))
}
