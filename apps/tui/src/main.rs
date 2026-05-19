mod terminal;

use anyhow::Result;
use clap::Parser;
use dolores_core::runtime::{AgentRuntime, AgentRuntimeOptions};
use terminal::{Args, new_current_session, repl, run_one_task, run_with_runtime_shutdown};

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_target(false)
        .compact()
        .init();

    let args = Args::parse();
    let current_session = new_current_session();
    let runtime = AgentRuntime::new(AgentRuntimeOptions {
        data_home: args.data_home.clone(),
        workspace: args.workspace.clone(),
        config: args.config.clone(),
        session: args.session.clone(),
        session_name: None,
    })?;
    let handle = runtime.start().await?;

    let result = if let Some(task) = args.task.as_deref() {
        let task = task.trim();
        if task.is_empty() {
            anyhow::bail!("--task must not be empty");
        }
        run_with_runtime_shutdown(
            run_one_task(&handle, &current_session, task, args.max_turns, args.quiet),
            &handle,
        )
        .await
    } else {
        run_with_runtime_shutdown(
            repl(&handle, &current_session, args.max_turns, args.quiet),
            &handle,
        )
        .await
    };
    runtime.shutdown().await?;
    result
}
