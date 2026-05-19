use anyhow::Result;
use clap::Parser;
use dolores_core::runtime::RuntimeHandle;
use rig_core::OneOrMany;
use rig_core::message::UserContent;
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

pub type CurrentSession = Arc<Mutex<Option<String>>>;

pub fn new_current_session() -> CurrentSession {
    Arc::new(Mutex::new(None))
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
    let result = handle
        .send_input_and_wait(OneOrMany::one(UserContent::text(task)), max_turns)
        .await;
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
