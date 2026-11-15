use anyhow::{Result, ensure};
use clap::{Parser, Subcommand};
use dolores_browser_mcp::{
    config::{Discovery, RuntimeLease, default_data_dir, native_data_dir},
    http,
    mcp::BrowserMcp,
    native, registration,
    runtime::BrowserRuntime,
};
use rmcp::ServiceExt;
use std::{collections::BTreeSet, net::SocketAddr, path::PathBuf, sync::Arc};
use tokio_util::sync::CancellationToken;

#[derive(Parser)]
#[command(
    version,
    about = "Rust browser MCP server and WebExtension native host"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Start the browser bridge and expose MCP over stdio and authenticated local HTTP.
    Serve {
        #[arg(long, default_value = "stdio", value_parser = ["stdio", "http"])]
        transport: String,
        #[arg(long, default_value = "127.0.0.1:0")]
        listen: SocketAddr,
        #[arg(long, default_value_os_t = default_data_dir())]
        data_dir: PathBuf,
        #[arg(long, value_delimiter = ',', default_value = "core,tabs")]
        profiles: Vec<String>,
    },
    /// Browser-owned stdio native messaging relay (also selected for browser launch arguments).
    Native {
        #[arg(long, default_value_os_t = native_data_dir())]
        data_dir: PathBuf,
    },
    /// Register a native messaging host for the current OS user.
    RegisterHost {
        #[arg(long)]
        browser: String,
        #[arg(long)]
        extension_id: String,
        #[arg(long)]
        manifest_dir: Option<PathBuf>,
        #[arg(long, default_value_os_t = default_data_dir())]
        data_dir: PathBuf,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let arguments = std::env::args_os().collect::<Vec<_>>();
    let native_launch = arguments.len() == 1
        || arguments.get(1).is_some_and(|argument| {
            let text = argument.to_string_lossy();
            text.starts_with("chrome-extension://") || text.ends_with(".json")
        });
    if native_launch {
        return native::run(&native_data_dir()).await;
    }
    match Cli::parse().command {
        Command::Native { data_dir } => native::run(&data_dir).await,
        Command::RegisterHost {
            browser,
            extension_id,
            manifest_dir,
            data_dir,
        } => {
            println!(
                "{}",
                registration::register_host(
                    &browser,
                    &extension_id,
                    &std::env::current_exe()?,
                    &data_dir,
                    manifest_dir.as_deref()
                )?
                .display()
            );
            Ok(())
        }
        Command::Serve {
            transport,
            listen,
            data_dir,
            profiles,
        } => serve(&transport, listen, data_dir, profiles).await,
    }
}

async fn serve(
    transport: &str,
    listen: SocketAddr,
    data_dir: PathBuf,
    profiles: Vec<String>,
) -> Result<()> {
    ensure!(
        profiles.iter().all(
            |profile| ["all", "core", "tabs", "state", "network", "debug"]
                .contains(&profile.as_str())
        ),
        "Unknown tool profile"
    );
    let lease = RuntimeLease::acquire(&data_dir, listen)?;
    let listener = tokio::net::TcpListener::bind(listen).await?;
    let address = listener.local_addr()?;
    let token = format!(
        "{}{}",
        uuid::Uuid::now_v7().simple(),
        uuid::Uuid::now_v7().simple()
    );
    let discovery = Discovery {
        protocol: dolores_browser::PROTOCOL_VERSION,
        http_url: format!("http://{address}"),
        ws_url: format!("ws://{address}/bridge"),
        token: token.clone(),
        pid: std::process::id(),
    };
    let runtime = Arc::new(BrowserRuntime::default());
    let shutdown = CancellationToken::new();
    let mcp = BrowserMcp::new(runtime.clone(), BTreeSet::from_iter(profiles));
    let router = http::router(mcp.clone(), token, shutdown.clone());
    lease.publish(&discovery)?;
    eprintln!(
        "Dolores Browser MCP: {}/mcp (discovery: {})",
        discovery.http_url,
        data_dir.join("runtime.json").display()
    );
    let http_shutdown = shutdown.clone();
    let mut http = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(http_shutdown.cancelled_owned())
            .await
    });
    let result = if transport == "stdio" {
        let service = mcp
            .serve_with_ct(rmcp::transport::io::stdio(), shutdown.clone())
            .await;
        match service {
            Ok(service) => {
                tokio::select! { result = service.waiting() => result.map(|_| ()).map_err(anyhow::Error::from), result = &mut http => result?.map_err(anyhow::Error::from), _ = tokio::signal::ctrl_c() => Ok(()) }
            }
            Err(error) => Err(error.into()),
        }
    } else {
        tokio::select! { result = &mut http => result?.map_err(anyhow::Error::from), _ = tokio::signal::ctrl_c() => Ok(()) }
    };
    shutdown.cancel();
    runtime.shutdown().await;
    if !http.is_finished()
        && tokio::time::timeout(std::time::Duration::from_secs(2), &mut http)
            .await
            .is_err()
    {
        http.abort();
    }
    result
}
