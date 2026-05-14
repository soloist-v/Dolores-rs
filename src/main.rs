use anyhow::{Context, Result};
use clap::Parser;
use dolores::agent::{
    AgentFactory, AgentRuntimeConfig, AutonomousAgent, EventHandler, RebuildBudget,
};
use dolores::config::{
    ConfigTemplateContext, load_app_config_with_context, normalize_windows_verbatim_path,
};
use dolores::model::{ModelClient, ModelProfile, StreamCallback};
use dolores::storage::{EventRecord, PrivateDir, RunLog};
use dolores::tools::{PfsToolRuntime, load_configured_tools};
use serde_json::{Value, json};
use std::future::Future;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, BufReader};
use uuid::Uuid;

#[derive(Parser, Debug)]
#[command(name = "dolores", about = "Workspace agent CLI")]
struct Args {
    #[arg(short, long)]
    task: Option<String>,
    #[arg(long, default_value_t = 4096)]
    max_turns: usize,
    #[arg(short, long)]
    quiet: bool,
    #[arg(short, long)]
    workspace: Option<PathBuf>,
    #[arg(long)]
    config: Option<PathBuf>,
    #[arg(long)]
    session: Option<String>,
}

#[derive(Default)]
struct StreamState {
    assistant_line_open: bool,
    thinking_line_open: bool,
}

#[derive(Clone, Copy)]
struct CliRunState<'a> {
    run_log: &'a RunLog,
    current_session: &'a Arc<Mutex<Option<String>>>,
    session_id: &'a str,
    private_dir_id: &'a str,
}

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
    let app_config = load_app_config_with_context(&config_path, base_template).await?;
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

    let stream_state = Arc::new(Mutex::new(StreamState::default()));
    let stream_text = if args.quiet {
        None
    } else {
        let state = stream_state.clone();
        Some(Arc::new(move |chunk: &str| {
            if chunk.is_empty() {
                return;
            }
            let mut st = state.lock().expect("stream state poisoned");
            if st.thinking_line_open {
                println!();
                st.thinking_line_open = false;
            }
            if !st.assistant_line_open {
                print!("  Agent> ");
                let _ = io::stdout().flush();
                st.assistant_line_open = true;
            }
            print!("{chunk}");
            let _ = io::stdout().flush();
        }) as StreamCallback)
    };
    let stream_thinking = if args.quiet {
        None
    } else {
        let state = stream_state.clone();
        Some(Arc::new(move |chunk: &str| {
            if chunk.is_empty() {
                return;
            }
            let mut st = state.lock().expect("stream state poisoned");
            if st.assistant_line_open {
                println!();
                st.assistant_line_open = false;
            }
            if !st.thinking_line_open {
                print!("  Thinking: ");
                let _ = io::stdout().flush();
                st.thinking_line_open = true;
            }
            print!("{chunk}");
            let _ = io::stdout().flush();
        }) as StreamCallback)
    };

    let model = ModelClient::new(
        app_config.api.base_url.clone(),
        api_key,
        app_config.llm.model.clone(),
        app_config.llm.max_retries,
        true,
        stream_text,
        stream_thinking,
    );
    let model_profile = ModelProfile::new(
        app_config.llm.model.clone(),
        app_config.llm.max_context_tokens,
        app_config.llm.prompt_budget_reserve_tokens(),
    )?;

    let pfs_runtime = PfsToolRuntime::create(workspace.clone(), process_dir.clone()).await?;
    let registry = load_configured_tools(
        workspace.clone(),
        config_dir.clone(),
        process_dir,
        pfs_runtime.clone(),
        &app_config.tools,
    )
    .await?;
    let private_dir = PrivateDir::create(private_dir.clone()).await?;
    let current_session: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let handler = build_event_handler(run_log.clone(), current_session.clone(), !args.quiet);

    let factory = AgentFactory::create(AgentRuntimeConfig {
        model,
        model_profile: Some(model_profile),
        tool_registry: Some(registry),
        private_dir: Some(private_dir),
        private_dir_base: None,
        private_dir_id: "main".into(),
        on_event: Some(handler),
        enable_virtual_tools: true,
        context_budget_fraction: app_config.agent.context_budget_fraction,
        context_slack_tokens: 256,
        override_max_prompt_tokens: None,
        rebuild_budget: RebuildBudget {
            max_reboot_depth_per_user_message: app_config
                .agent
                .rebooter
                .max_reboot_depth_per_user_message,
            target_chars: app_config.agent.rebooter.target_chars,
            hard_max_chars: app_config.agent.rebooter.hard_max_chars,
            max_builder_turns: app_config.agent.rebooter.max_builder_turns,
            artifacts: app_config.agent.rebooter.artifacts.clone(),
            schema: app_config.agent.rebooter.schema.clone(),
        },
        workspace_root: Some(workspace.clone()),
        app_config: Some(app_config.clone()),
        max_facts: Some(app_config.agent.max_facts),
    })
    .await?;

    let mut context = factory.create_context(
        &app_config.agent.system_prompt,
        &app_config.agent.identity,
        app_config.agent.rules.clone(),
        &app_config.agent.goal,
        &app_config.agent.output_contract,
    );
    context.set_context_archive_dir(&app_config.agent.context_archive_dir);
    let mut agent = AutonomousAgent::with_reboot_state(
        factory.clone(),
        factory.create_execution_agent(context),
        0,
        app_config.agent.context_archive_dir.clone(),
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

async fn run_with_pfs_shutdown<F>(future: F, pfs_runtime: &PfsToolRuntime) -> Result<()>
where
    F: Future<Output = Result<()>>,
{
    let result = tokio::select! {
        result = future => result,
        signal = tokio::signal::ctrl_c() => match signal {
            Ok(()) => {
                println!("Received SIGINT, shutting down");
                Ok(())
            },
            Err(exc) => Err(anyhow::anyhow!("failed to listen for Ctrl+C: {exc}")),
        },
    };
    println!("stop pfs...");
    pfs_runtime.shutdown_graceful().await;
    println!("finish pfs.");
    result
}

fn resolve_cli_path(launch_dir: &Path, value: Option<&Path>) -> PathBuf {
    let path = value.unwrap_or_else(|| Path::new("."));
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        launch_dir.join(path)
    }
}

fn normalize_session_id(value: Option<&str>) -> Result<String> {
    let id = value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().simple().to_string());
    if id.contains('/') || id.contains('\\') || id.contains("..") {
        anyhow::bail!("--session must be a simple id, not a path");
    }
    Ok(id)
}

fn current_exe_dir() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("failed to resolve current executable path")?;
    exe.parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow::anyhow!("failed to resolve executable directory"))
}

async fn resolve_config_path(
    launch_dir: &Path,
    workspace: &Path,
    explicit_config: Option<&Path>,
) -> Result<PathBuf> {
    let user_config = default_user_config_path();
    let exe_dir = current_exe_dir()?;
    let exe_config = exe_dir.join("config.yaml");
    resolve_config_path_with_candidates(
        launch_dir,
        workspace,
        explicit_config,
        user_config.as_deref(),
        &exe_config,
    )
    .await
}

async fn resolve_config_path_with_candidates(
    launch_dir: &Path,
    workspace: &Path,
    explicit_config: Option<&Path>,
    user_config: Option<&Path>,
    exe_config: &Path,
) -> Result<PathBuf> {
    if let Some(config) = explicit_config {
        let path = if config.is_absolute() {
            config.to_path_buf()
        } else {
            launch_dir.join(config)
        };
        if !tokio::fs::try_exists(&path).await? {
            anyhow::bail!("config file not found at {}", path.display());
        }
        return Ok(path);
    }

    let workspace_config = workspace.join(".dolores").join("config.yaml");
    if tokio::fs::try_exists(&workspace_config).await? {
        return Ok(workspace_config);
    }

    if let Some(user_config) = user_config
        && tokio::fs::try_exists(user_config).await?
    {
        return Ok(user_config.to_path_buf());
    }

    if tokio::fs::try_exists(&exe_config).await? {
        return Ok(exe_config.to_path_buf());
    }

    let mut looked = vec![workspace_config.display().to_string()];
    if let Some(user_config) = user_config {
        looked.push(user_config.display().to_string());
    }
    looked.push(exe_config.display().to_string());
    anyhow::bail!("config.yaml not found. Looked for {}", looked.join(", "));
}

fn default_user_config_path() -> Option<PathBuf> {
    user_home_dir().map(|home| home.join(".dolores").join("config.yaml"))
}

fn user_home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .or_else(|| {
                let drive = std::env::var_os("HOMEDRIVE")?;
                let path = std::env::var_os("HOMEPATH")?;
                Some(PathBuf::from(format!(
                    "{}{}",
                    drive.to_string_lossy(),
                    path.to_string_lossy()
                )))
            })
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

async fn run_one_task(
    agent: &mut AutonomousAgent,
    state: CliRunState<'_>,
    task: &str,
    max_turns: usize,
    quiet: bool,
) -> Result<()> {
    if !quiet {
        println!("Agent running (non-interactive, max_turns={max_turns}).\n");
    }
    state.run_log.start_session(
        state.session_id,
        task,
        state.private_dir_id,
        agent.generation_id() as i64,
    );
    *state
        .current_session
        .lock()
        .expect("session state poisoned") = Some(state.session_id.to_string());
    state.run_log.event(EventRecord {
        session_id: state.session_id.to_string(),
        event_type: "user_message".into(),
        turn: None,
        generation_id: agent.generation_id() as i64,
        reboot_depth: 0,
        phase: "main".into(),
        payload: json!({"text": task}),
    });
    let result = agent.run(task, max_turns).await;
    match result {
        Ok(result) => {
            state.run_log.end_session(state.session_id, "completed");
            state.run_log.flush().await;
            *state
                .current_session
                .lock()
                .expect("session state poisoned") = None;
            if !result.final_answer.trim().is_empty() {
                println!("\nAgent> {}\n", result.final_answer);
            }
            Ok(())
        }
        Err(exc) => {
            state.run_log.end_session(state.session_id, "error");
            state.run_log.flush().await;
            *state
                .current_session
                .lock()
                .expect("session state poisoned") = None;
            Err(exc.into())
        }
    }
}

async fn repl(
    agent: &mut AutonomousAgent,
    state: CliRunState<'_>,
    max_turns: usize,
    quiet: bool,
) -> Result<()> {
    println!("Dolores CLI. Type Ctrl+C or an empty line to exit.");
    let mut stdin = BufReader::new(tokio::io::stdin()).lines();
    loop {
        print!("\nYou> ");
        io::stdout().flush()?;
        let Some(input) = stdin.next_line().await? else {
            break;
        };
        let input = input.trim();
        match input {
            "exit" | "quit" | "q" | "quit\n" | "exit\n" => {
                break;
            }
            _ => {}
        }
        if input.is_empty() {
            continue;
        }
        if let Err(exc) = run_one_task(agent, state, input, max_turns, quiet).await {
            eprintln!("Error: {exc:#}");
        }
    }
    Ok(())
}

fn build_event_handler(
    run_log: RunLog,
    current_session: Arc<Mutex<Option<String>>>,
    trace: bool,
) -> EventHandler {
    Arc::new(move |event: &str, data: Value| {
        if trace {
            trace_event(event, &data);
        }
        let session_id = current_session
            .lock()
            .expect("session state poisoned")
            .clone();
        if let Some(session_id) = session_id {
            let turn = data.get("turn").and_then(Value::as_i64);
            let generation_id = data
                .get("generation_id")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let reboot_depth = data
                .get("reboot_depth")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let phase = data
                .get("phase")
                .and_then(Value::as_str)
                .unwrap_or("main")
                .to_string();
            run_log.event(EventRecord {
                session_id,
                event_type: event.to_string(),
                turn,
                generation_id,
                reboot_depth,
                phase,
                payload: data,
            });
        }
    })
}

fn trace_event(event: &str, data: &Value) {
    match event {
        "turn_start" => println!("  [Turn {}] {}", data["turn"], "-".repeat(44)),
        "model_call" => println!(
            "  [Turn {}] Calling model ({} messages, {} tools)...",
            data["turn"], data["message_count"], data["tool_count"]
        ),
        "model_response" => {
            close_stream_line();
            println!(
                "  [Turn {}] finish_reason={} tool_calls={} usage: prompt={:?} completion={:?} total={:?}",
                data["turn"],
                data["finish_reason"].as_str().unwrap_or(""),
                data["tool_call_count"],
                data["usage_prompt_tokens"],
                data["usage_completion_tokens"],
                data["usage_total_tokens"]
            );
        }
        "tool_start" => println!(
            "  [Tool] {}({})",
            data["tool_name"].as_str().unwrap_or("?"),
            truncate(&data["arguments"].to_string(), 160)
        ),
        "tool_result" => println!(
            "  [Tool] {} -> [{}] {}",
            data["tool_name"].as_str().unwrap_or("?"),
            if data["ok"].as_bool().unwrap_or(false) {
                "OK"
            } else {
                "ERROR"
            },
            truncate(data["result"].as_str().unwrap_or(""), 200)
        ),
        "silent_tool" => println!(
            "  [Silent tool] {} -> [{}] {}",
            data["tool_name"].as_str().unwrap_or("?"),
            if data["ok"].as_bool().unwrap_or(false) {
                "OK"
            } else {
                "ERROR"
            },
            truncate(data["result"].as_str().unwrap_or(""), 120)
        ),
        "turn_end" => println!(
            "  [Turn {}] {}",
            data["turn"],
            data["stop_reason"].as_str().unwrap_or("end")
        ),
        _ => {}
    }
}

fn close_stream_line() {
    println!();
}

fn truncate(text: &str, max_len: usize) -> String {
    if text.chars().count() <= max_len {
        text.to_string()
    } else {
        let mut s = text.chars().take(max_len).collect::<String>();
        s.push_str("...");
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_defaults_to_launch_dir_and_relative_paths_resolve_from_launch_dir() {
        let launch_dir = Path::new("D:/launch");
        assert_eq!(resolve_cli_path(launch_dir, None), launch_dir.join("."));
        assert_eq!(
            resolve_cli_path(launch_dir, Some(Path::new("project"))),
            launch_dir.join("project")
        );
    }

    #[tokio::test]
    async fn config_lookup_prefers_workspace_override() {
        let tmp = tempfile::tempdir().unwrap();
        let launch = tmp.path().join("launch");
        let workspace = tmp.path().join("workspace");
        let user_config = tmp.path().join("home/.dolores/config.yaml");
        let exe_config = tmp.path().join("exe/config.yaml");
        tokio::fs::create_dir_all(workspace.join(".dolores"))
            .await
            .unwrap();
        tokio::fs::write(workspace.join(".dolores/config.yaml"), "")
            .await
            .unwrap();
        tokio::fs::create_dir_all(user_config.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&user_config, "").await.unwrap();
        tokio::fs::create_dir_all(exe_config.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&exe_config, "").await.unwrap();
        let path = resolve_config_path_with_candidates(
            &launch,
            &workspace,
            None,
            Some(&user_config),
            &exe_config,
        )
        .await
        .unwrap();
        assert_eq!(path, workspace.join(".dolores/config.yaml"));
    }

    #[tokio::test]
    async fn config_lookup_uses_user_config_before_exe_config() {
        let tmp = tempfile::tempdir().unwrap();
        let launch = tmp.path().join("launch");
        let workspace = tmp.path().join("workspace");
        let user_config = tmp.path().join("home/.dolores/config.yaml");
        let exe_config = tmp.path().join("exe/config.yaml");
        tokio::fs::create_dir_all(user_config.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&user_config, "").await.unwrap();
        tokio::fs::create_dir_all(exe_config.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&exe_config, "").await.unwrap();

        let path = resolve_config_path_with_candidates(
            &launch,
            &workspace,
            None,
            Some(&user_config),
            &exe_config,
        )
        .await
        .unwrap();
        assert_eq!(path, user_config);
    }

    #[tokio::test]
    async fn config_lookup_falls_back_to_exe_config() {
        let tmp = tempfile::tempdir().unwrap();
        let launch = tmp.path().join("launch");
        let workspace = tmp.path().join("workspace");
        let user_config = tmp.path().join("home/.dolores/config.yaml");
        let exe_config = tmp.path().join("exe/config.yaml");
        tokio::fs::create_dir_all(exe_config.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&exe_config, "").await.unwrap();

        let path = resolve_config_path_with_candidates(
            &launch,
            &workspace,
            None,
            Some(&user_config),
            &exe_config,
        )
        .await
        .unwrap();
        assert_eq!(path, exe_config);
    }

    #[tokio::test]
    async fn explicit_config_is_resolved_from_launch_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let launch = tmp.path().join("launch");
        tokio::fs::create_dir_all(&launch).await.unwrap();
        tokio::fs::write(launch.join("custom.yaml"), "")
            .await
            .unwrap();
        let path = resolve_config_path(&launch, tmp.path(), Some(Path::new("custom.yaml")))
            .await
            .unwrap();
        assert_eq!(path, launch.join("custom.yaml"));
    }

    #[test]
    fn session_id_must_not_be_a_path() {
        assert!(normalize_session_id(Some("abc")).is_ok());
        assert!(normalize_session_id(Some("../abc")).is_err());
        assert!(normalize_session_id(Some("a/b")).is_err());
    }
}
