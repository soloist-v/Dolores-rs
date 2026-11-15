use super::{
    worker::{WorkerOutcome, WorkerRequest},
    *,
};
use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::Arc,
};
use tokio::{io::AsyncReadExt, sync::watch, task::JoinHandle};
use tokio_util::sync::CancellationToken;

const MAX_LOG: usize = 64 * 1024;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallationOverview {
    pub packages: Vec<InstallerPackage>,
    pub resources: Vec<InstalledResource>,
    pub defaults: BTreeMap<String, String>,
    pub jobs: Vec<InstallJob>,
    pub platform: String,
    pub default_install_root: String,
}

struct Task {
    cancel: CancellationToken,
    handle: JoinHandle<()>,
}
struct Inner {
    shutdown: tokio::sync::Mutex<()>,
    lock_released: std::sync::atomic::AtomicBool,
    host_lock: Arc<std::fs::File>,
    store: InstallationStore,
    tasks: parking_lot::Mutex<HashMap<String, Task>>,
    stopped: CancellationToken,
    notifications: parking_lot::Mutex<Option<JoinHandle<()>>>,
    worker_program: PathBuf,
    worker_args: Vec<String>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.stopped.cancel();
        if let Some(task) = self.notifications.get_mut().take() {
            task.abort();
        }
        for (_, task) in self.tasks.get_mut().drain() {
            task.cancel.cancel();
            task.handle.abort();
        }
    }
}

#[derive(Clone)]
pub struct InstallationManager {
    inner: Arc<Inner>,
}

impl InstallationManager {
    pub async fn new(store: InstallationStore, refresh_catalog: watch::Sender<()>) -> Result<Self> {
        Self::with_worker(
            store,
            refresh_catalog,
            std::env::current_exe()?,
            vec!["--dolores-installer-worker".into()],
        )
        .await
    }

    /// Embedding hosts can supply their own app entry point; this is host
    /// configuration and is never accepted from an installer manifest or API.
    pub async fn with_worker(
        store: InstallationStore,
        refresh_catalog: watch::Sender<()>,
        program: PathBuf,
        args: Vec<String>,
    ) -> Result<Self> {
        tokio::fs::create_dir_all(&store.root).await?;
        let host_lock = Arc::new(
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(store.root.join("host.lock"))?,
        );
        host_lock
            .try_lock()
            .context("Another installer host is already using this data directory")?;
        tokio::fs::create_dir_all(store.root.join("packages")).await?;
        tokio::fs::create_dir_all(store.root.join("jobs")).await?;
        tokio::fs::create_dir_all(store.root.join("staging")).await?;
        store.recover().await?;
        store.migrate_node_file().await?;
        let stopped = CancellationToken::new();
        let manager = Self {
            inner: Arc::new(Inner {
                shutdown: Default::default(),
                lock_released: Default::default(),
                host_lock,
                store: store.clone(),
                tasks: Default::default(),
                stopped: stopped.clone(),
                notifications: Default::default(),
                worker_program: program,
                worker_args: args,
            }),
        };
        let notifications = tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_millis(300));
            loop {
                tokio::select! { _ = stopped.cancelled() => break, _ = interval.tick() => {} }
                match store.flush_notifications().await {
                    Ok(true) => {
                        let _ = refresh_catalog.send(());
                    }
                    Ok(false) => {}
                    Err(error) => tracing::error!("Installer notification outbox: {error:#}"),
                }
            }
        });
        *manager.inner.notifications.lock() = Some(notifications);
        Ok(manager)
    }

    pub fn store(&self) -> &InstallationStore {
        &self.inner.store
    }

    pub async fn overview(&self) -> Result<InstallationOverview> {
        let mut jobs = self.store().jobs().await?;
        for job in &mut jobs {
            job.log.clear();
        }
        Ok(InstallationOverview {
            packages: self.store().packages().await?,
            resources: self.store().resources().await?,
            defaults: self.store().defaults().await?,
            jobs,
            platform: package::platform(),
            default_install_root: self
                .store()
                .paths
                .store(&self.store().paths.exe_dir.join("bin")),
        })
    }

    pub async fn import(&self, filename: &str, bytes: Vec<u8>) -> Result<InstallerPackage> {
        if ![".zip", ".tar.gz", ".tgz", ".gz"]
            .iter()
            .any(|suffix| filename.to_lowercase().ends_with(suffix))
        {
            bail!("Import a ZIP or tar.gz installer package")
        }
        self.import_bytes(Cow::Owned(bytes), None).await
    }

    pub(super) async fn import_bytes(
        &self,
        bytes: Cow<'static, [u8]>,
        builtin_id: Option<&str>,
    ) -> Result<InstallerPackage> {
        if bytes.len() > archive::MAX_ARCHIVE_BYTES {
            bail!("Installer archive exceeds 128 MiB")
        }
        let builtin_id = builtin_id.map(str::to_owned);
        let root = self.store().root.clone();
        let package = tokio::task::spawn_blocking(move || -> Result<InstallerPackage> {
            let staging = tempfile::tempdir_in(root.join("staging"))?;
            let archive_file = staging.path().join("source");
            std::fs::write(&archive_file, bytes)?;
            let extracted = staging.path().join("package");
            std::fs::create_dir(&extracted)?;
            archive::extract(&archive_file, &extracted)?;
            let manifest = package::validate(&extracted)?;
            if let Some(id) = &builtin_id {
                anyhow::ensure!(
                    &manifest.id == id,
                    "Built-in installer identity does not match {id}"
                );
            }
            let digest = package::tree_digest(&extracted)?;
            let destination = root.join("packages").join(&digest);
            if destination.exists() {
                if package::tree_digest(&destination)? != digest {
                    bail!("Stored installer package was modified")
                }
            } else {
                std::fs::rename(&extracted, destination)?;
            }
            Ok(InstallerPackage {
                digest,
                manifest,
                builtin: builtin_id.is_some(),
            })
        })
        .await??;
        if !package.builtin {
            if let Ok(existing) = self.store().package(&package.digest).await {
                return Ok(existing);
            }
        }
        self.store().register_package(&package).await?;
        Ok(package)
    }

    pub async fn start(&self, plan_id: &str) -> Result<InstallJob> {
        if self.inner.stopped.is_cancelled() {
            bail!("Installer host is stopping")
        }
        let (job, created) = self.store().claim(plan_id).await?;
        if created {
            self.launch(job.clone(), false)?;
        }
        Ok(job)
    }

    pub async fn verify(&self, id: &str) -> Result<InstallJob> {
        if self.inner.stopped.is_cancelled() {
            bail!("Installer host is stopping")
        }
        if self.inner.tasks.lock().contains_key(id) {
            bail!("Worker is finishing; retry verification shortly")
        }
        let job = self
            .store()
            .change_job(id, |job| {
                if !matches!(
                    job.state,
                    InstallState::NeedsAttention
                        | InstallState::WaitingForUser
                        | InstallState::Cancelled
                ) {
                    bail!("This job cannot be verified in its current state")
                }
                job.state = InstallState::Queued;
                job.message = "Verification queued".into();
                Ok(())
            })
            .await?;
        self.launch(job.clone(), true)?;
        Ok(job)
    }

    fn launch(&self, job: InstallJob, verify_only: bool) -> Result<()> {
        let mut tasks = self.inner.tasks.lock();
        if self.inner.stopped.is_cancelled() {
            bail!("Installer host is stopping; the queued job will be recovered on restart")
        }
        if tasks.contains_key(&job.id) {
            bail!("Job already has an active worker")
        }
        let cancel = self.inner.stopped.child_token();
        let store = self.store().clone();
        let program = self.inner.worker_program.clone();
        let args = self.inner.worker_args.clone();
        let id = job.id.clone();
        let task_id = id.clone();
        let token = cancel.clone();
        let owner = Arc::downgrade(&self.inner);
        let lease = self.inner.host_lock.clone();
        let handle = tokio::spawn(async move {
            let _lease = lease;
            if let Err(error) =
                execute(&store, job, verify_only, program, args, token, &_lease).await
            {
                let _ = store
                    .change_job(&task_id, |job| {
                        if job.state.active() {
                            job.state = InstallState::NeedsAttention;
                            job.message = format!("{error:#}");
                        }
                        Ok(())
                    })
                    .await;
            }
            if let Some(owner) = owner.upgrade() {
                owner.tasks.lock().remove(&task_id);
            }
        });
        tasks.insert(id, Task { cancel, handle });
        Ok(())
    }

    pub async fn cancel(&self, id: &str) -> Result<()> {
        let tasks = self.inner.tasks.lock();
        let task = tasks.get(id).context("Job is not running on this host")?;
        task.cancel.cancel();
        Ok(())
    }

    pub async fn shutdown_until(&self, deadline: tokio::time::Instant) -> Result<()> {
        let _shutdown = self.inner.shutdown.lock().await;
        if self
            .inner
            .lock_released
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Ok(());
        }
        self.inner.stopped.cancel();
        let tasks: Vec<_> = self
            .inner
            .tasks
            .lock()
            .drain()
            .map(|(_, task)| task)
            .collect();
        for mut task in tasks {
            if tokio::time::timeout_at(deadline, &mut task.handle)
                .await
                .is_err()
            {
                task.handle.abort();
                let _ = task.handle.await;
            }
        }
        let notification = self.inner.notifications.lock().take();
        if let Some(task) = notification {
            task.abort();
            let _ = task.await;
        }
        self.store().flush_notifications().await?;
        self.inner.host_lock.unlock()?;
        self.inner
            .lock_released
            .store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }
}

async fn execute(
    store: &InstallationStore,
    job: InstallJob,
    verify_only: bool,
    program: PathBuf,
    args: Vec<String>,
    cancel: CancellationToken,
    host_lock: &std::fs::File,
) -> Result<()> {
    if cancel.is_cancelled() {
        return mark_cancelled(store, &job.id).await;
    }
    let job_dir = store.root.join("jobs").join(&job.id);
    std::fs::create_dir_all(&job_dir)?;
    for name in ["start", "outcome.json"] {
        let path = job_dir.join(name);
        if path.exists() {
            std::fs::remove_file(path)?;
        }
    }
    let request = WorkerRequest {
        plan: job.plan.clone(),
        package_root: store.root.join("packages").join(&job.plan.package.digest),
        job_dir: job_dir.clone(),
        exe_dir: store.paths.exe_dir.clone(),
        verify_only,
    };
    worker::write_json(&job_dir.join("request.json"), &request)?;
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .env("DOLORES_INSTALLER_REQUEST", job_dir.join("request.json"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    process::configure(&mut command);
    process::inherit_host_lock(&mut command, host_lock);
    let mut child = command
        .spawn()
        .context("Could not launch the embedded installer worker")?;
    let scope = process::ProcessTree::attach(&child)?;
    let log = Arc::new(parking_lot::Mutex::new(job.log.clone()));
    let stdout = tokio::spawn(capture(
        child.stdout.take().context("Missing worker stdout")?,
        log.clone(),
    ));
    let stderr = tokio::spawn(capture(
        child.stderr.take().context("Missing worker stderr")?,
        log.clone(),
    ));
    store
        .change_job(&job.id, |job| {
            job.state = InstallState::Running;
            job.message = if verify_only {
                "Verifying"
            } else {
                "Installing"
            }
            .into();
            Ok(())
        })
        .await?;
    // A queued cancellation must not open the worker's execution gate.
    if cancel.is_cancelled() {
        drop(scope);
        let _ = child.kill().await;
        let _ = tokio::join!(stdout, stderr);
        return mark_cancelled(store, &job.id).await;
    }
    std::fs::write(job_dir.join("start"), [])?;
    let mut interval = tokio::time::interval(std::time::Duration::from_millis(500));
    let mut last_log = job.log;
    let status = loop {
        tokio::select! {
            result = child.wait() => break Some(result?),
            _ = cancel.cancelled() => break None,
            _ = interval.tick() => {
                let next = log.lock().clone();
                if next != last_log {
                    last_log = next.clone();
                    store.change_job(&job.id, |job| { job.log = next; Ok(()) }).await?;
                }
            }
        }
    };
    // Also terminate background grandchildren after a nominally successful script.
    drop(scope);
    if status.is_none() {
        let _ = child.kill().await;
    }
    let _ = tokio::join!(stdout, stderr);
    let latest = log.lock().clone();
    store
        .change_job(&job.id, |job| {
            job.log = latest;
            Ok(())
        })
        .await?;
    let Some(status) = status else {
        return mark_cancelled(store, &job.id).await;
    };
    if !status.success() {
        bail!(
            "Installer worker exited with {status}. Check its log, then verify or abandon this job."
        )
    }
    let outcome: WorkerOutcome =
        serde_json::from_slice(&std::fs::read(job_dir.join("outcome.json"))?)?;
    if outcome.waiting {
        store
            .change_job(&job.id, |job| {
                job.state = InstallState::WaitingForUser;
                job.message = outcome.message;
                Ok(())
            })
            .await?;
    } else {
        // Commit the exact snapshot the worker verified, not a reread of a
        // result file that an auxiliary process could have changed afterwards.
        let mut result = outcome
            .result
            .context("Worker did not return its verified result snapshot")?;
        store::validate_result(&job.plan, &result, &store.paths)?;
        for resource in &mut result.resources {
            environment::normalize_resource(resource, &store.paths)?;
        }
        store.finish(&job.id, result).await?;
    }
    Ok(())
}

async fn mark_cancelled(store: &InstallationStore, id: &str) -> Result<()> {
    store
        .change_job(id, |job| {
            job.state = InstallState::Cancelled;
            job.message =
                "Cancelled. Output keys remain reserved until verification or abandonment.".into();
            Ok(())
        })
        .await?;
    Ok(())
}

async fn capture(
    mut input: impl tokio::io::AsyncRead + Unpin,
    output: Arc<parking_lot::Mutex<String>>,
) {
    let mut buffer = [0; 4096];
    while let Ok(size) = input.read(&mut buffer).await {
        if size == 0 {
            break;
        }
        let mut output = output.lock();
        output.push_str(&String::from_utf8_lossy(&buffer[..size]));
        if output.len() > MAX_LOG {
            let mut start = output.len() - MAX_LOG;
            while !output.is_char_boundary(start) {
                start += 1;
            }
            output.drain(..start);
        }
    }
}
