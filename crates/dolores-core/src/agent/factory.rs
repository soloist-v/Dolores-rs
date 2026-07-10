use crate::agent::recovery::AgentRecovery;
use crate::agent::{AgentManager, AutonomousAgent};
use crate::database::model::{ModelData, SessionData, Table};
use crate::model::{ModelProfile, create_openai_completion_model};
use crate::storage::{DataHome, SessionStore};
use crate::tools::ToolRegistry;
use anyhow::Context;

pub async fn create_agent(
    system_prompt: String,
    identity: String,
    rules: Vec<String>,
    sess: SessionData,
    data_home: &DataHome,
    agent_manager: &AgentManager,
    sess_store: Option<SessionStore>,
    tools: ToolRegistry,
    create_recovery: bool,
) -> anyhow::Result<AutonomousAgent> {
    let workspace = std::path::Path::new(sess.workspace_path.as_str());
    let model = match sess.current_model_id {
        None => ModelData::default_model(data_home.db_pool())
            .await?
            .with_context(|| "no any model found")?,
        Some(id) => match ModelData::find_by_id(data_home.db_pool(), &id).await {
            Ok(a) => a,
            Err(e) => {
                crate::error!("the model: {id} not fonund: {}", e);
                ModelData::default_model(data_home.db_pool())
                    .await?
                    .with_context(|| "no any model found")?
            }
        },
    };
    let sess_store = match sess_store {
        None => SessionStore::create(sess.id.clone(), sess.session_dir.as_str()).await?,
        Some(a) => a,
    };
    // load model
    let model_profile = ModelProfile::new(
        model.id.clone(),
        model.capabilities.clone(),
        model.max_context_tokens,
        model.max_completion_tokens,
        model.max_parallel_tool_calls,
        model.temperature,
    )?;
    let provider = model.get_provider(data_home.db_pool()).await?;
    let model = create_openai_completion_model(provider.base_url, provider.key, model.api_model)?;
    // start create agent
    let recovery = if create_recovery {
        Some(AgentRecovery::new(
            workspace.to_path_buf(),
            sess.workspace_kind,
            sess_store.clone(),
            data_home.clone(),
            agent_manager.clone(),
        ))
    } else {
        None
    };
    let agent = AutonomousAgent::create(
        system_prompt,
        identity,
        rules,
        workspace.to_path_buf(),
        tools,
        sess_store,
        model,
        model_profile,
        recovery,
    )
    .await?;
    Ok(agent)
}
