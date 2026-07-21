use crate::agent::factory::create_agent;
use crate::database::model::{
    AgentKind, RuleData, SessionData, SessionStatus, Table, WorkspaceKind,
};
use crate::global::GlobalContext;
use crate::service::session::insert_with_default_resource_rules;
use crate::session::Session;
use crate::tools::toolset::{ToolSet, ToolSetBuilder};
use crate::utils::AsPosixPath;
use rig_core::OneOrMany;
use rig_core::message::UserContent;
use std::path::PathBuf;

pub async fn create_or_open_session(
    session_id: Option<String>,
    workspace: Option<PathBuf>,
    user_input: &Option<OneOrMany<UserContent>>,
    ctx: &GlobalContext,
) -> crate::Result<Session> {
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
            let name = match user_input {
                None => {
                    format!(
                        "{:?}{}",
                        workspace.file_name(),
                        chrono::Local::now().to_string()
                    )
                }
                Some(content) => 'a: {
                    if let UserContent::Text(t) = content.first_ref() {
                        let name = t.text.chars().take(25).collect::<String>();
                        break 'a name;
                    }
                    chrono::Local::now().to_string()
                }
            };
            let sess_store = ctx.data_home().create_session().await?;
            let now = chrono::Local::now().to_utc();
            let sess_data = SessionData {
                id: sess_store.session_id().to_string(),
                name,
                agent_kind: AgentKind::Main,
                parent_id: None,
                current_model_id: None,
                workspace_path: workspace.as_posix_path(),
                workspace_kind,
                session_dir: sess_store.root().as_posix_path(),
                status: SessionStatus::Ready,
                metadata: Default::default(),
                conversation_path: sess_store.conversation_db().as_posix_path(),
                created_at: now,
                updated_at: now,
            };
            if let Err(e) =
                insert_with_default_resource_rules(ctx.data_home().db_pool(), &sess_data).await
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
        toolset.clone(),
        true,
    )
    .await?;
    let id = agent.id().to_string();
    let handle = ctx.agent_manager().spawn(
        agent,
        Some(Box::new({
            let session_manager = ctx.session_manager().clone();
            move || {
                session_manager.remove(id.as_str());
            }
        })),
    )?;
    Ok(Session::new(toolset, handle, sess_store))
}
