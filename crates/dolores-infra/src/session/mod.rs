pub mod persistence;
pub mod resource;
use crate::agent::factory::create_agent;
use crate::agent::manager::AgentHandle;
use crate::database::model::{
    AgentKind, DEFAULT_PROJECT_ID, ProjectData, RuleData, SessionData, SessionStatus, Table,
    WorkspaceKind,
};
use crate::global::GlobalContext;
use crate::session::persistence::insert_with_default_resource_rules_and_project;
use crate::storage::SessionStore;
use crate::tools::toolset::{ToolSet, ToolSetBuilder};
use crate::utils::AsPosixPath;
use std::path::PathBuf;

pub struct SessionProjectAssignment {
    pub project_id: String,
    pub project_to_create: Option<ProjectData>,
}

pub async fn create_or_open_session(
    session_id: Option<String>,
    workspace: Option<PathBuf>,
    project: Option<SessionProjectAssignment>,
    name: Option<String>,
    ctx: &GlobalContext,
) -> crate::Result<(AgentHandle, SessionStore)> {
    let (sess_data, sess_store) = match session_id {
        None => {
            let mut workspace_kind = WorkspaceKind::Managed;
            let workspace = match workspace {
                None => ctx.data_home().create_workspace().await?,
                Some(w) => {
                    workspace_kind = WorkspaceKind::External;
                    w
                }
            };
            let sess_store = ctx.data_home().create_session().await?;
            let now = chrono::Local::now().to_utc();
            let name = match name {
                None => {
                    format!(
                        "{:?}{}",
                        workspace.file_name(),
                        chrono::Local::now().to_string()
                    )
                }
                Some(a) => a,
            };
            let sess_data = SessionData {
                id: sess_store.session_id().to_string(),
                name,
                agent_kind: AgentKind::Main,
                parent_id: None,
                current_model_id: None,
                project_id: project
                    .as_ref()
                    .map(|project| project.project_id.clone())
                    .unwrap_or_else(|| DEFAULT_PROJECT_ID.to_string()),
                workspace_path: workspace.as_posix_path(),
                workspace_kind,
                session_dir: sess_store.root().as_posix_path(),
                status: SessionStatus::Ready,
                extra_data: Default::default(),
                conversation_path: sess_store.conversation_db().as_posix_path(),
                latest_usage_json: None,
                created_at: now,
                updated_at: now,
            };
            if let Err(e) = insert_with_default_resource_rules_and_project(
                ctx.data_home().db_pool(),
                &sess_data,
                project
                    .as_ref()
                    .and_then(|project| project.project_to_create.as_ref()),
            )
            .await
            {
                crate::error!("error creating session data: {}", e);
                drop(sess_data);
                tokio::fs::remove_dir_all(sess_store.root()).await?;
                if let WorkspaceKind::Managed = workspace_kind {
                    tokio::fs::remove_dir_all(workspace).await?;
                }
                return Err(e.into());
            }
            (sess_data, sess_store)
        }
        Some(session_id) => {
            let sess_data =
                SessionData::find_by_id(ctx.data_home().db_pool(), session_id.as_str()).await?;
            let sess_store = ctx.data_home().open_session(session_id.as_str()).await?;
            (sess_data, sess_store)
        }
    };

    let builder = ToolSetBuilder {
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
