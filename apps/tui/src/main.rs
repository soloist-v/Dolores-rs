mod terminal;

use anyhow::Result;
use clap::Parser;
use dolores_core::runtime::{AgentRuntime, AgentRuntimeOptions};
use terminal::{Args, new_current_session, repl, run_one_task, run_with_runtime_shutdown};

#[tokio::main]
async fn main() -> Result<()> {
    init_terminal_logging();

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

fn init_terminal_logging() {
    let filter = std::env::var("DOLORES_LOG").unwrap_or_else(|_| "warn".to_string());
    let filter = tracing_subscriber::EnvFilter::try_new(filter)
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(false)
        .compact()
        .try_init();
}
