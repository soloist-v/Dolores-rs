use anyhow::{Context, Result};
use clap::Parser;
use dolores::agent::{
    AgentFactory, AgentRuntimeConfig, AutonomousAgent, EventHandler, RebuildBudget,
};
use dolores::config::{load_app_config_async, resolve_workspace_path};
use dolores::model::{ModelClient, ModelProfile, StreamCallback};
use dolores::storage::{EventRecord, PrivateDir, RunLog};
use dolores::tools::load_configured_tools;
use serde_json::{Value, json};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, BufReader};

#[derive(Parser, Debug)]
#[command(name = "dolores", about = "Workspace agent CLI")]
struct Args {
    #[arg(short, long)]
    task: Option<String>,
    #[arg(long, default_value_t = 4096)]
    max_turns: usize,
    #[arg(short, long)]
    quiet: bool,
    #[arg(long, default_value = "config.yaml")]
    config: PathBuf,
}

#[derive(Default)]
struct StreamState {
    assistant_line_open: bool,
    thinking_line_open: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_target(false)
        .compact()
        .init();

    let args = Args::parse();
    let project_root = std::env::current_dir()?;
    let config_path = if args.config.is_absolute() {
        args.config.clone()
    } else {
        project_root.join(&args.config)
    };
    let config_dir = config_path.parent().unwrap_or(&project_root).to_path_buf();
    let app_config = load_app_config_async(&config_path).await?;
    let key_path = resolve_workspace_path(&config_dir, &app_config.api.key_file);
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
    let workspace = resolve_workspace_path(&config_dir, &app_config.workspace_dir);
    tokio::fs::create_dir_all(&workspace).await?;
    let private_dir_path = resolve_workspace_path(&workspace, &app_config.storage.private_dir);
    let sqlite_path = resolve_workspace_path(&workspace, &app_config.observability.sqlite_path);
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

    let registry =
        load_configured_tools(workspace.clone(), config_dir.clone(), &app_config.tools).await?;
    let private_dir = PrivateDir::create(private_dir_path).await?;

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
        },
        workspace_root: Some(workspace.clone()),
        app_config: Some(app_config.clone()),
        max_facts: Some(app_config.agent.max_facts),
    })
    .await?;

    let context = factory.create_context(
        &app_config.agent.system_prompt,
        &app_config.agent.identity,
        app_config.agent.rules.clone(),
        &app_config.agent.goal,
        &app_config.agent.output_contract,
    );
    let mut agent = AutonomousAgent::new(factory.clone(), factory.create_execution_agent(context));

    if let Some(task) = args.task.as_deref() {
        let task = task.trim();
        if task.is_empty() {
            anyhow::bail!("--task must not be empty");
        }
        run_one_task(
            &mut agent,
            &run_log,
            &current_session,
            factory.private_dir_id(),
            task,
            args.max_turns,
            args.quiet,
        )
        .await?;
        return Ok(());
    }

    repl(
        &mut agent,
        &run_log,
        &current_session,
        factory.private_dir_id(),
        args.max_turns,
        args.quiet,
    )
    .await
}

async fn run_one_task(
    agent: &mut AutonomousAgent,
    run_log: &RunLog,
    current_session: &Arc<Mutex<Option<String>>>,
    private_dir_id: &str,
    task: &str,
    max_turns: usize,
    quiet: bool,
) -> Result<()> {
    if !quiet {
        println!("Agent running (non-interactive, max_turns={max_turns}).\n");
    }
    let session_id = run_log.start_session(task, private_dir_id, agent.generation_id() as i64);
    *current_session.lock().expect("session state poisoned") = Some(session_id.clone());
    run_log.event(EventRecord {
        session_id: session_id.clone(),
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
            run_log.end_session(&session_id, "completed");
            run_log.flush().await;
            *current_session.lock().expect("session state poisoned") = None;
            if !result.final_answer.trim().is_empty() {
                println!("\nAgent> {}\n", result.final_answer);
            }
            Ok(())
        }
        Err(exc) => {
            run_log.end_session(&session_id, "error");
            run_log.flush().await;
            *current_session.lock().expect("session state poisoned") = None;
            Err(exc)
        }
    }
}

async fn repl(
    agent: &mut AutonomousAgent,
    run_log: &RunLog,
    current_session: &Arc<Mutex<Option<String>>>,
    private_dir_id: &str,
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
        if input.is_empty() {
            break;
        }
        if let Err(exc) = run_one_task(
            agent,
            run_log,
            current_session,
            private_dir_id,
            input,
            max_turns,
            quiet,
        )
        .await
        {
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
