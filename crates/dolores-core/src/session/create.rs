use crate::agent::AgentManager;
use crate::agent::factory::create_agent;
use crate::database::model::{
    AgentKind, RuleData, SessionData, SessionStatus, Table, WorkspaceKind,
};
use crate::session::{Session, SessionManager};
use crate::storage::DataHome;
use crate::tools::toolset::{ToolSet, ToolSetBuilder};
use crate::utils::AsPosixPath;
use rig_core::OneOrMany;
use rig_core::message::UserContent;
use std::path::PathBuf;

pub async fn create_session(
    workspace: Option<PathBuf>,
    user_input: Option<OneOrMany<UserContent>>,
    data_home: &DataHome,
    agent_manager: &AgentManager,
    session_manager: SessionManager,
) -> crate::Result<Session> {
    let mut workspace_kind = WorkspaceKind::Managed;
    let workspace = match workspace {
        None => data_home.create_workspace().await?,
        Some(w) => {
            workspace_kind = WorkspaceKind::External;
            w
        }
    };
    let name = match user_input.as_ref() {
        None => {
            format!(
                "{:?}{}",
                workspace.file_name(),
                chrono::Local::now().to_string()
            )
        }
        Some(content) => 'a: {
            if let UserContent::Text(t) = content.first_ref() {
                break 'a t.text.clone();
            }
            chrono::Local::now().to_string()
        }
    };
    let sess_store = data_home.create_session().await?;
    let now = chrono::Local::now().to_utc();
    let sess = SessionData {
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
    if let Err(e) = sess.upsert(data_home.db_pool()).await {
        crate::error!("error creating session data: {}", e);
        drop(sess);
        tokio::fs::remove_dir_all(sess_store.root()).await?;
        if let WorkspaceKind::Managed = workspace_kind {
            tokio::fs::remove_dir_all(workspace).await?;
        }
        return Err(e.into());
    }
    let builder = ToolSetBuilder {
        session_id: sess.id.clone(),
        agent_manager: agent_manager.clone(),
        data_home: data_home.clone(),
    };
    let toolset = ToolSet::create(builder).await?;
    let tools = toolset.create_main_tools().await?;
    let mut rules: Vec<String> = RuleData::all(data_home.db_pool())
        .await?
        .into_iter()
        .map(|rule| rule.rule)
        .collect();
    rules.extend(crate::config::builtin_agent_rules());
    let agent = create_agent(
        crate::config::DEFAULT_SYSTEM_PROMPT.to_string(),
        crate::config::IDENTITY.to_string(),
        rules,
        sess.clone(),
        &data_home,
        &agent_manager,
        Some(sess_store.clone()),
        tools,
        true,
    )
    .await?;
    let id = agent.id().to_string();
    let handle = agent_manager.spawn(
        agent,
        Some(Box::new(move || {
            session_manager.remove(id.as_str());
        })),
    )?;
    if let Some(msg) = user_input {
        if let Err(_) = handle.try_send_input(msg.into_iter().collect()) {
            crate::error!("error sending user input");
        }
    }
    Ok(Session::new(toolset, handle, sess_store))
}
