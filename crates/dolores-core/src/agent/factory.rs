use crate::agent::recovery::AgentRecovery;
use crate::agent::{AgentManager, AutonomousAgent};
use crate::database::model::{ModelData, SessionData, Table};
use crate::model::{ModelProfile, create_openai_completion_model};
use crate::storage::DataHome;
use crate::tools::ToolRegistry;
use anyhow::Context;

pub async fn create_agent(
    system_prompt: String,
    identity: String,
    rules: Vec<String>,
    sess_data: SessionData,
    data_home: &DataHome,
    agent_manager: &AgentManager,
    tools: ToolRegistry,
    create_recovery: bool,
) -> anyhow::Result<AutonomousAgent> {
    if let Err(e) = SessionData::find_by_id(data_home.db_pool(), sess_data.id.as_str()).await {
        crate::error!("error finding database session: {}", e);
        sess_data.upsert(data_home.db_pool()).await?;
    }
    let workspace = std::path::Path::new(sess_data.workspace_path.as_str());
    let model = match sess_data.current_model_id {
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
    let sess_store = data_home.open_session(sess_data.id.as_str()).await?;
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
            sess_data.workspace_kind,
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
