use anyhow::Result;
use clap::Parser;
use dolores_core::agent::EventHandler;
use dolores_core::model::StreamCallback;
use dolores_core::runtime::RuntimeHandle;
use serde_json::Value;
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
    pub data_home: Option<PathBuf>,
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

pub async fn run_with_runtime_shutdown<F>(future: F, handle: &RuntimeHandle) -> Result<()>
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
    println!("stop runtime...");
    handle.stop().await?;
    println!("finish runtime.");
    result
}

pub async fn run_one_task(
    handle: &RuntimeHandle,
    current_session: &CurrentSession,
    task: &str,
    max_turns: usize,
    quiet: bool,
) -> Result<()> {
    if !quiet {
        println!("Agent running (non-interactive, max_turns={max_turns}).\n");
    }
    *current_session.lock().expect("session state poisoned") =
        Some(handle.session_id().to_string());
    let result = handle.send_input_and_wait(task, max_turns).await;
    *current_session.lock().expect("session state poisoned") = None;
    match result {
        Ok(result) => {
            if !result.final_answer.trim().is_empty() {
                println!("\nAgent> {}\n", result.final_answer);
            }
            Ok(())
        }
        Err(exc) => Err(exc),
    }
}

pub async fn repl(
    handle: &RuntimeHandle,
    current_session: &CurrentSession,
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
        if let Err(exc) = run_one_task(handle, current_session, input, max_turns, quiet).await {
            eprintln!("Error: {exc:#}");
        }
    }
    Ok(())
}

pub fn build_trace_event_handler(trace: bool) -> Option<EventHandler> {
    if !trace {
        return None;
    }
    Some(Arc::new(move |event: &str, data: Value| {
        trace_event(event, &data);
    }))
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
