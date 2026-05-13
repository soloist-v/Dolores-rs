mod client;
mod commands;
mod proc_base;

use clap::{CommandFactory, Parser, Subcommand};
use pfs_common::types::{parse_pid, Pid};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "pfs",
    version,
    about = "Control processes supervised by a running pfs-server.",
    long_about = "Control processes supervised by a running pfs-server.

Global options apply to every command:
  --server ADDR      IPC server address
  --config FILE      Explicit client config
  --cwd DIR          Project/workspace directory used to resolve proc/

Examples:
  pfs server status
  pfs spawn python.exe
  pfs spawn --wait 1 python.exe
  pfs spawn --name repl D:/Workspace/mix/Dolores/.venv/Scripts/python.exe
  pfs list
  pfs list --json
  pfs send 8f3a91c2b4d5479a9c0e6a1d3f4b88aa \"print('hello')\\n\"
  pfs send 8f3a91c2b4d5479a9c0e6a1d3f4b88aa --file input.bin
  pfs kill 8f3a91c2b4d5479a9c0e6a1d3f4b88aa
  pfs status 8f3a91c2b4d5479a9c0e6a1d3f4b88aa
  pfs clean --dry-run
  pfs clean 8f3a91c2b4d5479a9c0e6a1d3f4b88aa
  pfs --cwd D:/work/project list"
)]
struct Cli {
    /// Server address (overrides .pfs/config.yaml)
    #[arg(long, global = true)]
    server: Option<String>,

    /// Config file path
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    /// Working directory (defaults to current)
    #[arg(long, global = true)]
    cwd: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Start a process under PTY supervision.
    #[command(
        disable_help_flag = true,
        long_about = "Start a process under PTY supervision.

The first positional argument is the executable. Every argument after it is
passed verbatim to the target process, including values beginning with '-' or
'--'. Because of that, use `pfs help spawn` to view this help; `pfs spawn EXE
--help` is sent to EXE.

Examples:
  pfs spawn python.exe
  pfs spawn --wait 1 python.exe
  pfs spawn D:/Workspace/mix/Dolores/.venv/Scripts/python.exe --version
  pfs spawn --name py -w D:/Workspace/mix/Dolores D:/Workspace/mix/Dolores/.venv/Scripts/python.exe
  pfs spawn -e RUST_LOG=info cargo run --manifest-path Cargo.toml
  pfs spawn --rows 40 --cols 120 powershell.exe"
    )]
    Spawn {
        /// Executable to run (basename used as logical name unless --name is set)
        exe: String,
        /// Passed verbatim to <exe>, including values that start with `-` or `--`.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
        /// Environment pair KEY=VALUE (repeatable); passed to child only (not persisted in config).
        #[arg(short = 'e', long = "env")]
        envs: Vec<String>,
        /// Current working directory for the child process.
        #[arg(short = 'w', long = "workdir", id = "spawn_cwd")]
        cwd: Option<String>,
        /// Logical name stored in process `comm` (defaults to basename of exe when omitted).
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        /// PTY height in rows (Unix PTY initial size).
        #[arg(long, default_value = "24")]
        rows: u16,
        /// PTY width in columns (Unix PTY initial size).
        #[arg(long, default_value = "80")]
        cols: u16,
        /// Seconds to wait after spawn, then print the current stdout snapshot.
        #[arg(long, value_name = "SECONDS")]
        wait: Option<f64>,
    },
    /// Send bytes to a process stdin.
    #[command(long_about = "Send bytes to a process stdin.

Without --raw, MESSAGE uses C-style escape expansion:
  \\\\  \\n  \\r  \\t  \\0  \\xHH  \\\"  \\'

Use --raw for literal text bytes. Use --file to send file bytes unchanged;
--file - reads bytes from this command's stdin until EOF.

Examples:
  pfs send 8f3a91c2b4d5479a9c0e6a1d3f4b88aa \"print('hello')\\n\"
  pfs send 8f3a91c2b4d5479a9c0e6a1d3f4b88aa --raw \"C:\\\\Users\\\\me\\\\out.log\"
  pfs send 8f3a91c2b4d5479a9c0e6a1d3f4b88aa --file payload.bin
  pfs send 8f3a91c2b4d5479a9c0e6a1d3f4b88aa --file script.py
  Get-Content payload.bin -Raw | pfs send 8f3a91c2b4d5479a9c0e6a1d3f4b88aa --file -")]
    Send {
        /// Supervised PID (shown by `pfs list` after spawn).
        #[arg(value_parser = parse_pid_arg)]
        pid: Pid,
        /// Payload text; escape sequences are expanded unless `--raw` is set.
        message: Option<String>,
        /// Disable escape processing (keep `\` as the byte 0x5C).
        #[arg(long)]
        raw: bool,
        /// Read bytes from a file and send them as-is. Use `-` to read from stdin.
        #[arg(long, value_name = "PATH", conflicts_with = "raw")]
        file: Option<String>,
    },
    /// List processes currently tracked by the running server.
    #[command(long_about = "List processes currently tracked by the running server.

By default this is scoped to the current workspace's proc/ directory. Use
--all to include all workspaces the server has seen during this server session.

Examples:
  pfs list
  pfs list --json
  pfs list --all
  pfs --cwd D:/work/project list")]
    List {
        /// Include processes from every client proc workspace touched on the server this session (not scoped to cwd proc dir).
        #[arg(long)]
        all: bool,
        /// Print JSON array matching server list response.
        #[arg(long)]
        json: bool,
    },
    /// Stop a supervised process.
    #[command(long_about = "Stop a supervised process.

On Unix, SIGNAL may be a number or common name such as SIGTERM, TERM, SIGKILL,
KILL, SIGINT, or INT. On Windows the signal argument is accepted but ignored;
the process is terminated through Win32 APIs.

Examples:
  pfs kill 8f3a91c2b4d5479a9c0e6a1d3f4b88aa
  pfs kill 8f3a91c2b4d5479a9c0e6a1d3f4b88aa SIGTERM
  pfs kill 8f3a91c2b4d5479a9c0e6a1d3f4b88aa SIGKILL
  pfs kill 8f3a91c2b4d5479a9c0e6a1d3f4b88aa 9")]
    Kill {
        /// Supervised PID.
        #[arg(value_parser = parse_pid_arg)]
        pid: Pid,
        /// Signal name or number (SIGTERM, SIGKILL, 15, …). Default: Unix 15/SIGTERM; Windows ignores.
        signal: Option<String>,
    },
    /// Show status for a supervised process.
    #[command(
        long_about = "Show status for a supervised process in the current workspace.

Examples:
  pfs status 8f3a91c2b4d5479a9c0e6a1d3f4b88aa
  pfs --cwd D:/work/project status 8f3a91c2b4d5479a9c0e6a1d3f4b88aa"
    )]
    Status {
        /// Supervised PID.
        #[arg(value_parser = parse_pid_arg)]
        pid: Pid,
    },
    /// Remove local archived or untracked proc directories.
    #[command(
        long_about = "Remove local proc directories that are not tracked by the
current server for this workspace.

With PID, matching running/<pid>, legacy <pid>, and history/<pid> directories
are considered. Without PID, untracked running directories and all history
archives are considered. Directories for PIDs still tracked by the current
server are left in place. Use --dry-run to preview removals.

Examples:
  pfs clean --dry-run
  pfs clean
  pfs clean 8f3a91c2b4d5479a9c0e6a1d3f4b88aa
  pfs --cwd D:/work/project clean"
    )]
    Clean {
        /// Supervised PID; omit to prune untracked running dirs and history archives.
        #[arg(value_parser = parse_pid_arg)]
        pid: Option<Pid>,
        /// Print directories that would be removed without deleting them.
        #[arg(long)]
        dry_run: bool,
    },
    /// Server health and daemon commands.
    #[command(long_about = "Server health and daemon commands.

Examples:
  pfs server status
  pfs --server 127.0.0.1:9527 server status")]
    Server {
        #[command(subcommand)]
        action: ServerAction,
    },
}

#[derive(Subcommand, Debug)]
enum ServerAction {
    /// Check whether the configured server is reachable.
    #[command(
        long_about = "Check whether the configured server is reachable and print a small
summary of currently tracked processes.

Examples:
  pfs server status
  pfs --server 127.0.0.1:9527 server status"
    )]
    Status,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "pfs_client=info".parse().unwrap()),
        )
        .init();

    if maybe_print_spawn_help()? {
        return Ok(());
    }

    let cli = Cli::parse();

    // Resolve working directory
    let cwd = cli
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    // Discover config
    let config = if let Some(path) = &cli.config {
        Some(
            pfs_common::config::ClientConfig::load_from_file(path)
                .map_err(|e| anyhow::anyhow!("{e}"))?,
        )
    } else {
        pfs_common::config::ClientConfig::discover(&cwd).map(|(c, _)| c)
    };

    // Resolve server address
    let server_addr = cli
        .server
        .clone()
        .or_else(|| config.as_ref().map(|c| c.server.addr.clone()))
        .unwrap_or_else(|| "127.0.0.1:9527".to_string());

    let proc_base_str = crate::proc_base::proc_base_absolute(&cwd, &config)?;

    match cli.command {
        Commands::Spawn {
            exe,
            args,
            envs,
            cwd: spawn_cwd,
            name,
            rows,
            cols,
            wait,
        } => {
            commands::spawn::run(
                &server_addr,
                &proc_base_str,
                exe,
                args,
                envs,
                spawn_cwd,
                name,
                rows,
                cols,
                wait,
            )
            .await?;
        }
        Commands::Send {
            pid,
            message,
            raw,
            file,
        } => {
            commands::send::run(&server_addr, &proc_base_str, pid, message, raw, file).await?;
        }
        Commands::List { all, json } => {
            let proc_filter = if all {
                None
            } else {
                Some(proc_base_str.as_str())
            };
            commands::list::run(&server_addr, proc_filter, json).await?;
        }
        Commands::Kill { pid, signal } => {
            commands::kill::run(&server_addr, &proc_base_str, pid, signal).await?;
        }
        Commands::Status { pid } => {
            commands::status::run(&server_addr, &proc_base_str, pid).await?;
        }
        Commands::Clean { pid, dry_run } => {
            commands::clean::run(&server_addr, &proc_base_str, &cwd, pid, dry_run, &config).await?;
        }
        Commands::Server { action } => match action {
            ServerAction::Status => {
                commands::server_cmd::status(&server_addr).await?;
            }
        },
    }

    Ok(())
}

fn maybe_print_spawn_help() -> anyhow::Result<bool> {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    for pair in args.windows(2) {
        if pair[0] == "spawn" && (pair[1] == "--help" || pair[1] == "-h") {
            let mut cmd = Cli::command();
            let Some(spawn) = cmd.find_subcommand_mut("spawn") else {
                return Ok(false);
            };
            spawn.print_long_help()?;
            println!();
            return Ok(true);
        }
    }
    Ok(false)
}

fn parse_pid_arg(s: &str) -> Result<Pid, String> {
    parse_pid(s)
}
