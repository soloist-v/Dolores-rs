//! Embeddable Dolores application server. This crate deliberately has no binary.
pub mod api;
pub mod application;
mod diagnostics;
pub mod events;
mod http;
mod operations;
pub mod runtime;

use anyhow::Result;
use runtime::Application;
use serde::Serialize;
use std::{
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::Arc,
};
use tokio::{sync::watch, task::JoinHandle};

#[derive(Clone)]
pub struct WebAsset {
    pub path: &'static str,
    pub content_type: &'static str,
    pub bytes: &'static [u8],
}
pub struct ServerOptions {
    pub bind: SocketAddr,
    pub data_home: Option<PathBuf>,
    pub assets: &'static [WebAsset],
}
impl Default for ServerOptions {
    fn default() -> Self {
        Self {
            bind: SocketAddr::from(([0, 0, 0, 0], 0)),
            data_home: None,
            assets: &[],
        }
    }
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInfo {
    pub local_url: String,
    pub addresses: Vec<String>,
    pub port: u16,
}

pub struct Server {
    pub info: ServerInfo,
    app: Arc<Application>,
    stop: watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
}
impl Server {
    pub async fn start(options: ServerOptions) -> Result<Self> {
        let listener = tokio::net::TcpListener::bind(options.bind).await?;
        let address = listener.local_addr()?;
        let app = Application::new(options.data_home).await?;
        let (stop, mut stopped) = watch::channel(false);
        let router = http::router(app.clone(), options.assets, stopped.clone());
        let task = tokio::spawn(async move {
            let result = axum::serve(listener, router)
                .with_graceful_shutdown(async move {
                    let _ = stopped.wait_for(|stopped| *stopped).await;
                })
                .await;
            if let Err(error) = result {
                tracing::error!(%error,"Dolores server failed");
            }
        });
        let port = address.port();
        let local_url = format!("http://127.0.0.1:{port}");
        let mut addresses = Vec::new();
        if address.ip().is_unspecified() {
            // Route-selected LAN address needs no external packet or internet access.
            if let Ok(socket) = std::net::UdpSocket::bind("0.0.0.0:0") {
                if socket.connect("192.0.2.1:80").is_ok() {
                    if let Ok(local) = socket.local_addr() {
                        if !local.ip().is_loopback() {
                            addresses.push(url(local.ip(), port));
                        }
                    }
                }
            }
        } else if !address.ip().is_loopback() {
            addresses.push(url(address.ip(), port));
        }
        if !addresses.contains(&local_url) {
            addresses.push(local_url.clone());
        }
        Ok(Self {
            info: ServerInfo {
                local_url,
                addresses,
                port,
            },
            app,
            stop,
            task: Some(task),
        })
    }
    pub async fn shutdown(&mut self) {
        let _ = self.stop.send(true);
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        if tokio::time::timeout_at(deadline, self.app.shutdown())
            .await
            .is_err()
        {
            tracing::warn!("Agent shutdown exceeded the host shutdown deadline");
        }
        if let Some(mut task) = self.task.take() {
            if tokio::time::timeout_at(deadline, &mut task).await.is_err() {
                task.abort();
            }
        }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}
fn url(ip: IpAddr, port: u16) -> String {
    format!("http://{}", SocketAddr::new(ip, port))
}
