use super::config::PfsToolConfig;
use crate::tools::core::normalize_windows_verbatim_path;
use pfs_server::ProcessManager;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

pub struct PfsResource {
    pub runtimes: crate::runtimes::RuntimeLibrary,
    pub workspace: PathBuf,
    pub process_dir: PathBuf,
}

#[async_trait::async_trait]
impl crate::tools::resource::ResourceSpec for PfsResource {
    type State = PfsToolRuntime;
    async fn start(&self, _: &crate::tools::resource::StartContext) -> anyhow::Result<Self::State> {
        let mut runtime = PfsToolRuntime::create(self.workspace.clone(), self.process_dir.clone()).await?;
        runtime.runtimes = self.runtimes.clone();
        Ok(runtime)
    }
    async fn close(
        &self,
        state: Self::State,
        _: &crate::tools::resource::ShutdownContext,
    ) -> anyhow::Result<()> {
        state.shutdown_graceful().await;
        Ok(())
    }
}

#[derive(Clone)]
pub struct PfsToolRuntime {
    pub(super) runtimes: crate::runtimes::RuntimeLibrary,
    pub(super) manager: Arc<ProcessManager>,
    pub(super) workspace: PathBuf,
    pub(super) process_dir: PathBuf,
    pub(super) proc_base: String,
    pub(super) config: PfsToolConfig,
    pub(super) liveness_sweeper: Arc<Mutex<Option<JoinHandle<()>>>>,
    pub(super) shutdown_started: Arc<Mutex<bool>>,
}
impl PfsToolRuntime {
    pub fn config(&self) -> &PfsToolConfig {
        &self.config
    }
}

impl PfsToolRuntime {
    pub async fn create(workspace: PathBuf, process_dir: PathBuf) -> anyhow::Result<Self> {
        let workspace = normalize_windows_verbatim_path(tokio::fs::canonicalize(&workspace).await?);
        tokio::fs::create_dir_all(&process_dir).await?;
        let process_dir =
            normalize_windows_verbatim_path(tokio::fs::canonicalize(&process_dir).await?);
        let manager = Arc::new(ProcessManager::new());
        let liveness_sweeper = manager.spawn_liveness_sweeper();
        Ok(Self {
            runtimes: crate::runtimes::RuntimeLibrary::discover(&crate::utils::paths::current_exe_dir()?),
            manager,
            workspace,
            proc_base: process_dir.to_string_lossy().to_string(),
            process_dir,
            config: PfsToolConfig::default(),
            liveness_sweeper: Arc::new(Mutex::new(Some(liveness_sweeper))),
            shutdown_started: Arc::new(Mutex::new(false)),
        })
    }

    pub async fn shutdown_graceful(&self) {
        {
            let mut started = self.shutdown_started.lock().await;
            if *started {
                return;
            }
            *started = true;
        }
        self.manager.shutdown_graceful().await;
        if let Some(handle) = self.liveness_sweeper.lock().await.take() {
            handle.abort();
            let _ = handle.await;
        }
    }

    pub fn process_dir(&self) -> &Path {
        &self.process_dir
    }

    pub fn with_config(mut self, config: PfsToolConfig) -> Self {
        self.config = config;
        self
    }

    #[cfg(test)]
    async fn active_process_count(&self) -> usize {
        self.manager.list(Some(&self.proc_base)).await.len()
    }
}
