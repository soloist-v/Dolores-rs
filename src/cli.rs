use anyhow::Result;
use clap::Parser;
use dolores::agent::{AutonomousAgent, EventHandler};
use dolores::model::StreamCallback;
use dolores::storage::{EventRecord, RunLog};
use dolores::tools::PfsToolRuntime;
use serde_json::{Value, json};
use std::future::Future;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, BufReader};

#[derive(Parser, Debug)]
#[command(name = "dolores", about = "Workspace agent CLI")]
pub struct Args {
    #[arg(short, long)]
    pub task: Option<String>,
    #[arg(long, default_value_t = 4096)]
    pub max_turns: usize,
    #[arg(short, long)]
    pub quiet: bool,
    #[arg(short, long)]
    pub workspace: Option<PathBuf>,
    #[arg(long)]
    pub config: Option<PathBuf>,
    #[arg(long)]
    pub session: Option<String>,
}

#[derive(Default)]
struct StreamState {
    assistant_line_open: bool,
    thinking_line_open: bool,
}

pub type CurrentSession = Arc<Mutex<Option<String>>>;

#[derive(Clone, Copy)]
pub struct CliRunState<'a> {
    pub run_log: &'a RunLog,
    pub current_session: &'a CurrentSession,
    pub session_id: &'a str,
    pub private_dir_id: &'a str,
}

pub fn new_current_session() -> CurrentSession {
    Arc::new(Mutex::new(None))
}

pub fn build_stream_callbacks(quiet: bool) -> (Option<StreamCallback>, Option<StreamCallback>) {
    let stream_state = Arc::new(Mutex::new(StreamState::default()));
    let stream_text = if quiet {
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
    let stream_thinking = if quiet {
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

    (stream_text, stream_thinking)
}

pub async fn run_with_pfs_shutdown<F>(future: F, pfs_runtime: &PfsToolRuntime) -> Result<()>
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

pub async fn run_one_task(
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

pub async fn repl(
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

pub fn build_event_handler(
    run_log: RunLog,
    current_session: CurrentSession,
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
        "turn_end" => println!(
            "  [Turn {}] {}",
            data["turn"],
            data["stop_reason"].as_str().unwrap_or("end")
        ),
        "context_rebuild_start" => {
            close_stream_line();
            println!("  {}", "=".repeat(68));
            println!("  [Context Rebuild] STARTING");
            println!(
                "  generation={} reboot_depth={}",
                data["generation_id"], data["reboot_depth"]
            );
            println!(
                "  reason: {}",
                truncate(data["reason"].as_str().unwrap_or(""), 180)
            );
            println!(
                "  archive: {}",
                data["archived_md_path"].as_str().unwrap_or("")
            );
            println!("  {}", "=".repeat(68));
        }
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
