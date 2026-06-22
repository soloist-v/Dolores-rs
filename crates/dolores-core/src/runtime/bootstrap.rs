use super::{RuntimeInner, RuntimeNotification, actor::run_log_notifier};
use crate::agent::{
    AgentFactory, AgentLogRef, AgentLogger, AgentManager, AgentRuntimeConfig, ToolRegistryBuilder,
};
use crate::config::{
    AppConfig, ConfigTemplateContext, ModelRefConfig, load_app_config_with_context,
    normalize_windows_verbatim_path,
};
use crate::model::{ModelProfile, create_openai_completion_model};
use crate::storage::{
    DataHome, PrivateDir, ResolvedModelConfig, RunLog, RunLogNotifier, SessionStore,
    resolve_data_home,
};
use crate::tools::{PfsToolRuntime, load_configured_tool_specs};
use crate::utils::paths::{
    AsPosixPath, current_exe_dir, normalize_session_id, resolve_cli_path, resolve_config_path,
};
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{Mutex, broadcast};

pub(crate) async fn build_runtime_inner(
    launch_dir: &Path,
    options: super::AgentRuntimeOptions,
    notifications: broadcast::Sender<RuntimeNotification>,
) -> Result<RuntimeInner> {
    build_runtime_inner_with_manager(launch_dir, options, notifications, AgentManager::new()).await
}

pub(crate) async fn build_runtime_inner_with_manager(
    launch_dir: &Path,
    options: super::AgentRuntimeOptions,
    notifications: broadcast::Sender<RuntimeNotification>,
    agent_manager: AgentManager,
) -> Result<RuntimeInner> {
    build_runtime_inner_with_manager_and_notifier(
        launch_dir,
        options,
        Some(run_log_notifier(notifications)),
        agent_manager,
    )
    .await
}

pub(crate) async fn build_runtime_inner_with_manager_and_notifier(
    launch_dir: &Path,
    options: super::AgentRuntimeOptions,
    run_log_notifier: Option<RunLogNotifier>,
    agent_manager: AgentManager,
) -> Result<RuntimeInner> {
    let exe_dir = current_exe_dir()?;
    let data_home_path = resolve_data_home(launch_dir, options.data_home.as_deref())?;
    let data_home = DataHome::open(data_home_path).await?;
    let workspace_arg = options
        .workspace
        .as_deref()
        .map(|path| resolve_cli_path(launch_dir, Some(path)));
    let session_id_arg = options
        .session
        .as_deref()
        .map(|id| normalize_session_id(Some(id)))
        .transpose()?;
    let runtime_session = data_home
        .prepare_runtime_session(
            session_id_arg.as_deref(),
            options.session_name.as_deref(),
            workspace_arg,
        )
        .await?;
    let workspace = runtime_session.workspace.clone();
    tokio::fs::create_dir_all(&workspace).await?;
    let workspace = normalize_windows_verbatim_path(tokio::fs::canonicalize(&workspace).await?);
    let data_home_config = ensure_data_home_config(data_home.root()).await?;
    let config_override =
        if options.config.is_none() && tokio::fs::try_exists(&data_home_config).await? {
            Some(data_home_config.as_path())
        } else {
            options.config.as_deref()
        };
    let config_path = resolve_config_path(launch_dir, &workspace, config_override).await?;
    let config_dir = config_path.parent().unwrap_or(launch_dir).to_path_buf();
    let session_id = runtime_session.session_id.clone();
    let session_dir = runtime_session.session_dir.clone();
    let private_dir = runtime_session.private_dir.clone();
    let process_dir = runtime_session.process_dir.clone();
    let base_template = ConfigTemplateContext {
        data_home: data_home.root().to_path_buf(),
        workspace: workspace.clone(),
        config_dir: config_dir.clone(),
        exe_dir,
        session_id: session_id.clone(),
        private_dir: private_dir.clone(),
        session_dir: session_dir.clone(),
        process_dir: process_dir.clone(),
    };
    let app_config = load_app_config_with_context(&config_path, base_template.clone()).await?;
    let private_dir_path =
        normalize_windows_verbatim_path(tokio::fs::canonicalize(&private_dir).await?);
    let run_log =
        RunLog::init_with_notifier(&session_dir.join("session.sqlite"), run_log_notifier).await?;
    let session_store = SessionStore::create(session_dir.clone()).await?;

    let resolved_model =
        resolve_startup_model(&data_home, &session_id, &app_config.agent.model).await?;
    let (model, model_profile) = create_model(&resolved_model).await?;

    let pfs_runtime = PfsToolRuntime::create(workspace.clone(), process_dir.clone()).await?;
    let tool_specs = load_configured_tool_specs(base_template.clone(), &app_config.tools).await?;
    let tool_registry_builder = ToolRegistryBuilder::new(
        base_template.clone(),
        data_home.pool(),
        pfs_runtime.clone(),
        agent_manager.clone(),
        tool_specs,
        app_config.tools.command_timeout_max_ms,
        app_config.mcp.clone(),
    );
    let private_dir = PrivateDir::create(private_dir_path.clone()).await?;
    let log_ref = AgentLogRef {
        id: session_id.clone(),
        session_db_path: session_dir.join("session.sqlite"),
        conversation_path: session_dir.join("conversation.jsonl"),
    };
    let agent_logger = AgentLogger::with_session_index(
        log_ref,
        run_log.clone(),
        data_home.clone(),
        session_id.clone(),
        "main",
    );
    let factory = AgentFactory::create(AgentRuntimeConfig {
        agent_id: session_id.clone(),
        model,
        model_profile: Some(model_profile),
        parallel_tool_calls: resolved_model.parallel_tool_calls.unwrap_or(true),
        max_parallel_tool_calls: app_config.agent.max_parallel_tool_calls,
        tool_registry_builder,
        private_dir,
        private_dir_id: "main".into(),
        session_store: session_store.clone(),
        session_db_path: session_dir.join("session.sqlite"),
        conversation_path: session_dir.join("conversation.jsonl"),
        agent_logger: agent_logger.clone(),
        workspace_root: Some(workspace.clone()),
        app_config: Some(app_config.clone()),
    })
    .await?;

    let context = if let Some(mut restored) = session_store.load_context().await? {
        restored.set_workspace(workspace.as_posix_path());
        restored
    } else {
        factory.create_context(
            &app_config.agent.system_prompt,
            &app_config.agent.identity,
            app_config.agent.all_rules(),
        )
    };
    let agent = factory.create_autonomous_agent(context).await?;

    Ok(RuntimeInner {
        agent: Arc::new(Mutex::new(agent)),
        factory,
        data_home,
        run_log,
        session_id,
        session_dir,
        private_dir: private_dir_path,
        pfs_runtime,
        agent_manager,
        agent_logger,
    })
}

async fn ensure_data_home_config(data_home: &Path) -> Result<PathBuf> {
    let config = data_home.join("config.yaml");
    if tokio::fs::try_exists(&config).await? {
        return Ok(config);
    }
    tokio::fs::create_dir_all(data_home).await?;
    let text = load_default_config_yaml().await?;
    tokio::fs::write(&config, text).await?;
    Ok(config)
}

async fn load_default_config_yaml() -> Result<String> {
    for path in default_config_yaml_candidate_paths()? {
        if tokio::fs::try_exists(&path).await? {
            return Ok(tokio::fs::read_to_string(path).await?);
        }
    }
    Ok(serde_yaml::to_string(&AppConfig::default())?)
}

fn default_config_yaml_candidate_paths() -> Result<Vec<PathBuf>> {
    let exe_dir = current_exe_dir()?;
    let cwd = std::env::current_dir()?;
    Ok(vec![
        exe_dir.join("config.yaml"),
        exe_dir.join("bin").join("config.yaml"),
        cwd.join("config.yaml"),
        cwd.join("bin").join("config.yaml"),
    ])
}

async fn resolve_startup_model(
    data_home: &DataHome,
    session_id: &str,
    config_model: &ModelRefConfig,
) -> Result<ResolvedModelConfig> {
    if let Some(model_id) = data_home.session_model_id(session_id).await? {
        return data_home.resolve_model(&model_id).await;
    }
    match config_model {
        ModelRefConfig::None => {
            let model_id = data_home.default_model_id().await?.ok_or_else(|| {
                anyhow::anyhow!(
                    "no model configured; add a model in the desktop model manager or select one in config.yaml"
                )
            })?;
            let resolved = data_home.resolve_model(&model_id).await?;
            data_home.set_session_model(session_id, &model_id).await?;
            Ok(resolved)
        }
        ModelRefConfig::Id(model_id) => {
            let resolved = data_home.resolve_model(model_id).await?;
            data_home.set_session_model(session_id, model_id).await?;
            Ok(resolved)
        }
        ModelRefConfig::Inline(model) => {
            let model_id = data_home.upsert_inline_model(model).await?;
            data_home.set_session_model(session_id, &model_id).await?;
            data_home.resolve_inline_model(model).await
        }
    }
}

pub(super) async fn apply_model_selection(inner: &RuntimeInner, model_id: &str) -> Result<()> {
    let resolved = inner.data_home.resolve_model(model_id).await?;
    let (model, profile) = create_model(&resolved).await?;
    inner.agent.lock().await.set_model(model, profile).await;
    Ok(())
}

async fn create_model(
    resolved: &ResolvedModelConfig,
) -> Result<(crate::model::RigCompletionModel, ModelProfile)> {
    let api_key = resolved.key.trim().to_string();
    let model = create_openai_completion_model(
        resolved.base_url.clone(),
        api_key,
        resolved.api_model.clone(),
    )?;
    let profile = ModelProfile::new(
        resolved.api_model.clone(),
        resolved.capabilities.clone(),
        resolved.max_context_tokens,
        resolved.max_completion_tokens,
    )?;
    Ok((model, profile))
}
