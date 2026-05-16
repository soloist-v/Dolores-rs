mod terminal;

use anyhow::{Context, Result};
use clap::Parser;
use dolores_core::agent::{AgentFactory, AgentRuntimeConfig, AutonomousAgent, RebuildBudget};
use dolores_core::config::{
    ConfigTemplateContext, load_app_config_with_context, normalize_windows_verbatim_path,
};
use dolores_core::model::{ModelClient, ModelClientOptions, ModelProfile};
use dolores_core::storage::{PrivateDir, RunLog, SessionStore};
use dolores_core::tools::{PfsToolRuntime, load_configured_tools};
use dolores_core::utils::paths::{
    current_exe_dir, normalize_session_id, resolve_cli_path, resolve_config_path,
};
use std::path::PathBuf;
use terminal::{
    Args, CliRunState, build_event_handler, build_stream_callbacks, new_current_session, repl,
    run_one_task, run_with_pfs_shutdown,
};

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_target(false)
        .compact()
        .init();

    let args = Args::parse();
    let launch_dir = std::env::current_dir()?;
    let workspace = resolve_cli_path(&launch_dir, args.workspace.as_deref());
    tokio::fs::create_dir_all(&workspace).await?;
    let workspace = normalize_windows_verbatim_path(tokio::fs::canonicalize(&workspace).await?);
    let config_path = resolve_config_path(&launch_dir, &workspace, args.config.as_deref()).await?;
    let config_dir = config_path.parent().unwrap_or(&launch_dir).to_path_buf();
    let exe_dir = current_exe_dir()?;
    let session_id = normalize_session_id(args.session.as_deref())?;
    let session_dir = workspace
        .join(".dolores")
        .join("sessions")
        .join(&session_id);
    tokio::fs::create_dir_all(&session_dir).await?;
    let session_dir = normalize_windows_verbatim_path(tokio::fs::canonicalize(&session_dir).await?);
    let private_dir = session_dir.join("private");
    let process_dir = session_dir.join("processes");
    let base_template = ConfigTemplateContext {
        workspace: workspace.clone(),
        config_dir: config_dir.clone(),
        exe_dir,
        session_id: session_id.clone(),
        private_dir: private_dir.clone(),
        session_dir: session_dir.clone(),
        process_dir: process_dir.clone(),
    };
    let app_config = load_app_config_with_context(&config_path, base_template.clone()).await?;
    let key_path = PathBuf::from(&app_config.api.key_file);
    let api_key = tokio::fs::read_to_string(&key_path)
        .await
        .with_context(|| {
            format!(
                "API key file not found or unreadable at {}",
                key_path.display()
            )
        })?
        .trim()
        .to_string();
    tokio::fs::create_dir_all(&private_dir).await?;
    let private_dir = normalize_windows_verbatim_path(tokio::fs::canonicalize(&private_dir).await?);
    let sqlite_path = PathBuf::from(&app_config.observability.sqlite_path);
    let run_log = RunLog::init(&sqlite_path).await?;
    let session_store = SessionStore::create(session_dir.clone()).await?;

    let (stream_text, stream_thinking) = build_stream_callbacks(args.quiet);

    let model = ModelClient::new(
        app_config.api.base_url.clone(),
        api_key,
        app_config.llm.model.clone(),
        ModelClientOptions {
            max_retries: app_config.llm.max_retries,
            stream: true,
            parallel_tool_calls: app_config.llm.parallel_tool_calls,
            on_stream_text: stream_text,
            on_stream_thinking_delta: stream_thinking,
        },
    );
    let model_profile = ModelProfile::new(
        app_config.llm.model.clone(),
        app_config.llm.max_context_tokens,
        app_config.llm.max_completion_tokens,
    )?;

    let pfs_runtime = PfsToolRuntime::create(workspace.clone(), process_dir.clone()).await?;
    let registry =
        load_configured_tools(base_template, pfs_runtime.clone(), &app_config.tools).await?;
    let private_dir = PrivateDir::create(private_dir.clone()).await?;
    let current_session = new_current_session();
    let handler = build_event_handler(run_log.clone(), current_session.clone(), !args.quiet);

    let factory = AgentFactory::create(AgentRuntimeConfig {
        model,
        model_profile: Some(model_profile),
        tool_registry: Some(registry),
        private_dir: Some(private_dir),
        private_dir_base: None,
        private_dir_id: "main".into(),
        session_store: Some(session_store.clone()),
        on_event: Some(handler),
        enable_virtual_tools: true,
        context_budget_fraction: app_config.agent.context_budget_fraction,
        context_slack_tokens: 256,
        override_max_prompt_tokens: None,
        rebuild_budget: RebuildBudget {
            target_chars: app_config.agent.rebuilder.target_chars,
            hard_max_chars: app_config.agent.rebuilder.hard_max_chars,
            max_builder_turns: app_config.agent.rebuilder.max_builder_turns,
            artifacts: app_config.agent.rebuilder.artifacts.clone(),
            schema: app_config.agent.rebuilder.schema.clone(),
        },
        workspace_root: Some(workspace.clone()),
        app_config: Some(app_config.clone()),
        max_facts: Some(app_config.agent.max_facts),
    })
    .await?;

    let context = if let Some(mut restored) = session_store
        .load_context(Some(app_config.agent.max_facts))
        .await?
    {
        restored.set_workspace(workspace.to_string_lossy().replace('\\', "/"));
        restored
    } else {
        factory.create_context(
            &app_config.agent.system_prompt,
            &app_config.agent.identity,
            app_config.agent.rules.clone(),
        )
    };
    let mut agent = AutonomousAgent::with_reboot_state(
        factory.clone(),
        factory.create_execution_agent(context),
        0,
        0,
    );

    if let Some(task) = args.task.as_deref() {
        let task = task.trim();
        if task.is_empty() {
            anyhow::bail!("--task must not be empty");
        }
        return run_with_pfs_shutdown(
            run_one_task(
                &mut agent,
                CliRunState {
                    run_log: &run_log,
                    current_session: &current_session,
                    session_id: &session_id,
                    private_dir_id: factory.private_dir_id(),
                },
                task,
                args.max_turns,
                args.quiet,
            ),
            &pfs_runtime,
        )
        .await;
    }

    run_with_pfs_shutdown(
        repl(
            &mut agent,
            CliRunState {
                run_log: &run_log,
                current_session: &current_session,
                session_id: &session_id,
                private_dir_id: factory.private_dir_id(),
            },
            args.max_turns,
            args.quiet,
        ),
        &pfs_runtime,
    )
    .await
}
