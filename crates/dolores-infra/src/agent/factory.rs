use crate::agent::recovery::AgentRecovery;
use crate::agent::{AgentManager, AutonomousAgent};
use crate::database::model::{SessionData, Table, ToolCatalogData};
use crate::model::{
    ModelProfile, create_completion_model, get_model_default, merge_additional_params,
};
use crate::session::persistence::insert_with_default_resource_rules;
use crate::storage::DataHome;
use crate::tools::toolset::AgentTools;

pub async fn create_agent(
    system_prompt: String,
    identity: String,
    rules: Vec<String>,
    mut sess_data: SessionData,
    data_home: &DataHome,
    agent_manager: &AgentManager,
    tools: AgentTools,
    create_recovery: bool,
) -> anyhow::Result<AutonomousAgent> {
    if tools.scope.id != sess_data.id {
        anyhow::bail!("agent session must match its scope")
    }
    if tools.owner.is_none() && tools.scope.depth == 0 {
        anyhow::bail!("descendant agents must receive a forked scope")
    }
    if let Err(e) = SessionData::find_by_id(data_home.db_pool(), sess_data.id.as_str()).await {
        crate::error!("error finding database session: {}", e);
        insert_with_default_resource_rules(data_home.db_pool(), &sess_data).await?;
    }
    let store = data_home.open_session(&sess_data.id).await?;
    let configuration = if let Some(value) =
        crate::storage::conversation::configuration::get(store.read_pool()).await?
    {
        value
    } else {
        let selected = crate::model::get_model_default(
            data_home.db_pool(),
            sess_data.current_model_id.clone(),
            &data_home.get_config(),
            sess_data.agent_kind,
        )
        .await?;
        crate::storage::conversation::configuration::seal(
            store.conversation_pool(),
            &sess_data,
            &selected.id,
        )
        .await?
    };
    sess_data.workspace_path = configuration.binding.workspace.canonical_path;
    sess_data.workspace_kind =
        serde_json::from_value(serde_json::json!(configuration.binding.workspace.kind))?;
    sess_data.project_id = configuration.binding.project_id;
    sess_data.current_model_id = Some(configuration.execution.model_id);
    sess_data.extra_data.model_additional_params = configuration.execution.model_parameters;
    let workspace = std::path::Path::new(sess_data.workspace_path.as_str());
    let cfg = data_home.get_config();
    let model = get_model_default(
        data_home.db_pool(),
        sess_data.current_model_id.clone(),
        &cfg,
        sess_data.agent_kind,
    )
    .await?;
    let sess_store = data_home.open_session(sess_data.id.as_str()).await?;
    // load model
    let model_profile = ModelProfile::new(
        model.id.clone(),
        model.capabilities.clone(),
        model.max_context_tokens,
        model.max_completion_tokens,
        model.max_parallel_tool_calls,
        model.temperature,
        model.max_retries,
        merge_additional_params(
            &model.default_additional_params,
            &sess_data.extra_data.model_additional_params,
        ),
    )?;
    let provider = model.get_provider(data_home.db_pool()).await?;
    let model = create_completion_model(
        model.api_protocol,
        provider.base_url,
        provider.key,
        model.api_model,
    )?;
    ToolCatalogData::sync(sess_store.conversation_pool(), &tools.scope.snapshots()).await?;
    // start create agent
    let recovery = if create_recovery {
        Some(AgentRecovery::new(
            workspace.to_path_buf(),
            sess_data.workspace_kind,
            sess_data.project_id.clone(),
            sess_store.clone(),
            tools.scope.clone(),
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
        tools.scope,
        tools.owner,
        sess_store,
        model,
        model_profile,
        recovery,
        data_home.db_pool().clone(),
        agent_manager.runtime(),
    )
    .await?;
    Ok(agent)
}
