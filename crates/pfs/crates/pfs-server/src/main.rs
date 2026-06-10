use clap::Parser;
use pfs_common::config::ServerConfig;
use pfs_server::{server, web, ProcessManager};
use std::path::PathBuf;
use tracing_subscriber::EnvFilter;

#[derive(Parser, Debug)]
#[command(name = "pfs-server", about = "PFS Process Server")]
struct Cli {
    /// Config file path
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Listen address for IPC
    #[arg(long)]
    listen: Option<String>,

    /// Process root directory
    #[arg(long)]
    proc_root: Option<PathBuf>,

    /// Web UI address
    #[arg(long)]
    web_addr: Option<String>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("pfs_server=info".parse()?))
        .init();

    let cli = Cli::parse();

    // Load config
    let mut config = if let Some(path) = &cli.config {
        let content = std::fs::read_to_string(path)?;
        serde_yaml::from_str::<ServerConfig>(&content)?
    } else {
        ServerConfig::default()
    };

    // CLI overrides
    if let Some(addr) = cli.listen {
        config.listen_addr = addr;
    }
    if let Some(root) = cli.proc_root {
        config.proc_root = root;
    }
    if let Some(addr) = cli.web_addr {
        config.web_addr = addr;
    }

    tracing::info!("PFS Server starting...");
    tracing::info!("  IPC listen: {}", config.listen_addr);
    tracing::info!("  Web UI:     {}", config.web_addr);

    // Create process manager
    let pm = std::sync::Arc::new(ProcessManager::new());

    pm.mark_orphan_process_dirs().await;
    pm.cleanup_stale_snapshot_dirs().await;
    let liveness_sweeper = pm.spawn_liveness_sweeper();

    // Start IPC server and Web server concurrently
    let pm_ipc = pm.clone();
    let pm_web = pm.clone();
    let pm_shutdown = pm.clone();
    let listen_addr = config.listen_addr.clone();
    let web_addr = config.web_addr.clone();

    tokio::select! {
        res = tokio::signal::ctrl_c() => {
            if res.is_ok() {
                tracing::info!("interrupt received — stopping supervised processes…");
            } else if let Err(e) = res {
                tracing::error!("ctrl_c: {e}");
            }
            pm_shutdown.shutdown_graceful().await;
            liveness_sweeper.abort();
            return Ok(());
        }
        res = server::run_ipc_server(listen_addr, pm_ipc) => {
            if let Err(e) = res {
                tracing::error!("IPC server error: {e}");
            }
            pm_shutdown.shutdown_graceful().await;
            liveness_sweeper.abort();
        }
        res = web::run_web_server(web_addr, pm_web) => {
            if let Err(e) = res {
                tracing::error!("Web server error: {e}");
            }
            pm_shutdown.shutdown_graceful().await;
            liveness_sweeper.abort();
        }
    }

    Ok(())
}
