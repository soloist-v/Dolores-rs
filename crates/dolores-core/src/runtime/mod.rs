use crate::agent::{
    AgentFactory, AgentRunResult, AgentRunStatus, AgentRuntimeConfig, AutonomousAgent,
    RebuildBudget,
};
use crate::config::{
    ConfigTemplateContext, ModelRefConfig, load_app_config_with_context,
    normalize_windows_verbatim_path,
};
use crate::model::{ModelClient, ModelClientOptions, ModelProfile, StreamCallback};
use crate::storage::{
    ChatItemRecord, DataHome, EventRecord, PrivateDir, ResolvedModelConfig, RunLog, SessionStore,
    SessionSummary, StreamChunkEvent, StreamChunkRecord, ToolCallRecord, resolve_data_home,
};
use crate::tools::{PfsToolRuntime, load_configured_tools};
use crate::utils::paths::{
    current_exe_dir, normalize_session_id, resolve_cli_path, resolve_config_path,
};
use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex as StdMutex,
    atomic::{AtomicBool, AtomicU8, Ordering},
};
use tokio::sync::{Mutex, broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;
use uuid::Uuid;

pub type RunId = String;

#[derive(Clone, Default)]
pub struct AgentRuntimeOptions {
    pub data_home: Option<PathBuf>,
    pub workspace: Option<PathBuf>,
    pub config: Option<PathBuf>,
    pub session: Option<String>,
    pub session_name: Option<String>,
    pub stream_text: Option<StreamCallback>,
    pub stream_thinking: Option<StreamCallback>,
    pub on_event: Option<crate::agent::EventHandler>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunStatus {
    Completed,
    Error,
    Interrupted,
}

#[derive(Debug, Clone)]
pub enum RuntimeNotification {
    Started {
        session_id: String,
    },
    Stopped {
        session_id: String,
    },
    RunStarted {
        session_id: String,
        run_id: RunId,
    },
    RunFinished {
        session_id: String,
        run_id: RunId,
        status: RunStatus,
        final_answer: Option<String>,
    },
    AgentEvent {
        session_id: String,
        event_type: String,
    },
    DataChanged {
        session_id: String,
        entity_kind: Option<String>,
        entity_id: Option<String>,
        seq: Option<i64>,
    },
    Error {
        session_id: String,
        message: String,
    },
}

pub struct AgentRuntime {
    launch_dir: PathBuf,
    options: AgentRuntimeOptions,
    state: Arc<RuntimeState>,
    handle: StdMutex<Option<RuntimeHandle>>,
    join: StdMutex<Option<JoinHandle<()>>>,
    start_error: StdMutex<Option<String>>,
}

#[derive(Clone)]
pub struct RuntimeHandle {
    tx: mpsc::Sender<RuntimeCommand>,
    notifications: broadcast::Sender<RuntimeNotification>,
    session_id: String,
    data_home: DataHome,
    run_log: RunLog,
    state: Arc<RuntimeState>,
}

impl PartialEq for RuntimeHandle {
    fn eq(&self, other: &Self) -> bool {
        self.session_id == other.session_id && self.data_home == other.data_home
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuntimeLifecycle {
    Idle = 0,
    Starting = 1,
    Started = 2,
    Stopping = 3,
    Stopped = 4,
}

struct RuntimeState {
    lifecycle: AtomicU8,
    running: AtomicBool,
}

struct RuntimeInner {
    agent: Arc<Mutex<AutonomousAgent>>,
    factory: AgentFactory,
    data_home: DataHome,
    run_log: RunLog,
    session_id: String,
    pfs_runtime: PfsToolRuntime,
    log_context: Arc<StdMutex<RuntimeLogContext>>,
    model_callbacks: ModelCallbacks,
}

#[derive(Clone)]
struct ModelCallbacks {
    stream_text: Option<StreamCallback>,
    stream_thinking: Option<StreamCallback>,
}

struct ActiveRun {
    run_id: RunId,
    join: JoinHandle<()>,
    stop_requested: Arc<AtomicBool>,
}

#[derive(Debug, Clone, Default)]
struct RuntimeLogContext {
    run_id: Option<RunId>,
    turn: Option<i64>,
    generation_id: i64,
    reboot_depth: i64,
    phase: String,
}

enum RuntimeCommand {
    SendInput {
        run_id: RunId,
        input: String,
        max_turns: usize,
        started: oneshot::Sender<Result<RunId>>,
        finished: Option<oneshot::Sender<Result<AgentRunResult>>>,
    },
    Interrupt {
        reply: oneshot::Sender<Result<()>>,
    },
    SetModel {
        model_id: String,
        reply: oneshot::Sender<Result<()>>,
    },
    Shutdown {
        reply: oneshot::Sender<Result<()>>,
    },
    RunFinished {
        run_id: RunId,
        result: crate::Result<AgentRunResult>,
        finished: Option<oneshot::Sender<Result<AgentRunResult>>>,
    },
}

impl RuntimeLifecycle {
    fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Idle,
            1 => Self::Starting,
            2 => Self::Started,
            3 => Self::Stopping,
            _ => Self::Stopped,
        }
    }
}

impl RuntimeState {
    fn new() -> Self {
        Self {
            lifecycle: AtomicU8::new(RuntimeLifecycle::Idle as u8),
            running: AtomicBool::new(false),
        }
    }

    fn lifecycle(&self) -> RuntimeLifecycle {
        RuntimeLifecycle::from_u8(self.lifecycle.load(Ordering::Acquire))
    }

    fn cas(&self, from: RuntimeLifecycle, to: RuntimeLifecycle) -> bool {
        self.lifecycle
            .compare_exchange(from as u8, to as u8, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    fn start_cas(&self) -> bool {
        self.cas(RuntimeLifecycle::Idle, RuntimeLifecycle::Starting)
    }

    fn started_cas(&self) -> bool {
        self.cas(RuntimeLifecycle::Starting, RuntimeLifecycle::Started)
    }

    fn stop_cas(&self) -> bool {
        self.cas(RuntimeLifecycle::Started, RuntimeLifecycle::Stopping)
    }

    fn stopped_cas(&self, from: RuntimeLifecycle) -> bool {
        self.cas(from, RuntimeLifecycle::Stopped)
    }

    fn mark_stopped(&self) -> bool {
        self.running.store(false, Ordering::Release);
        self.lifecycle
            .swap(RuntimeLifecycle::Stopped as u8, Ordering::AcqRel)
            != RuntimeLifecycle::Stopped as u8
    }

    fn begin_run(&self) -> Result<()> {
        match self.lifecycle() {
            RuntimeLifecycle::Started => {}
            RuntimeLifecycle::Idle => return Err(anyhow!("AgentRuntime is not started")),
            RuntimeLifecycle::Starting => return Err(anyhow!("AgentRuntime is starting")),
            RuntimeLifecycle::Stopping => return Err(anyhow!("AgentRuntime is stopping")),
            RuntimeLifecycle::Stopped => return Err(anyhow!("AgentRuntime is stopped")),
        }
        self.running
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| anyhow!("AgentRuntime is busy running another input"))?;
        Ok(())
    }

    fn finish_run(&self) {
        self.running.store(false, Ordering::Release);
    }
}

impl AgentRuntime {
    pub fn new(options: AgentRuntimeOptions) -> Result<Self> {
        let launch_dir = std::env::current_dir()?;
        Ok(Self::new_from_launch_dir(launch_dir, options))
    }

    pub fn new_from_launch_dir(
        launch_dir: impl Into<PathBuf>,
        options: AgentRuntimeOptions,
    ) -> Self {
        Self {
            launch_dir: launch_dir.into(),
            options,
            state: Arc::new(RuntimeState::new()),
            handle: StdMutex::new(None),
            join: StdMutex::new(None),
            start_error: StdMutex::new(None),
        }
    }

    pub async fn start(&self) -> Result<RuntimeHandle> {
        if self.state.start_cas() {
            return self.start_once().await;
        }
        match self.state.lifecycle() {
            RuntimeLifecycle::Started => self
                .handle
                .lock()
                .expect("runtime handle mutex poisoned")
                .clone()
                .ok_or_else(|| anyhow!("AgentRuntime reached Started without a handle")),
            RuntimeLifecycle::Starting => Err(anyhow!("AgentRuntime is already starting")),
            RuntimeLifecycle::Stopping => Err(anyhow!("AgentRuntime is stopping")),
            RuntimeLifecycle::Stopped => {
                if let Some(error) = self
                    .start_error
                    .lock()
                    .expect("runtime start_error mutex poisoned")
                    .clone()
                {
                    return Err(anyhow!(error));
                }
                Err(anyhow!("AgentRuntime is stopped"))
            }
            RuntimeLifecycle::Idle => Err(anyhow!("AgentRuntime start state changed unexpectedly")),
        }
    }

    async fn start_once(&self) -> Result<RuntimeHandle> {
        let (tx, rx) = mpsc::channel(64);
        let (notifications, _) = broadcast::channel(512);
        let inner = match build_runtime_inner(
            &self.launch_dir,
            self.options.clone(),
            notifications.clone(),
        )
        .await
        {
            Ok(inner) => inner,
            Err(exc) => {
                let message = format!("{exc:#}");
                *self
                    .start_error
                    .lock()
                    .expect("runtime start_error mutex poisoned") = Some(message);
                self.state.stopped_cas(RuntimeLifecycle::Starting);
                return Err(exc);
            }
        };

        let session_id = inner.session_id.clone();
        let handle = RuntimeHandle {
            tx: tx.clone(),
            notifications: notifications.clone(),
            session_id,
            data_home: inner.data_home.clone(),
            run_log: inner.run_log.clone(),
            state: self.state.clone(),
        };
        let join = tokio::spawn(runtime_actor(
            inner,
            rx,
            tx,
            notifications,
            self.state.clone(),
        ));
        *self.handle.lock().expect("runtime handle mutex poisoned") = Some(handle.clone());
        *self.join.lock().expect("runtime join mutex poisoned") = Some(join);
        if !self.state.started_cas() {
            return Err(anyhow!(
                "AgentRuntime failed to transition from Starting to Started"
            ));
        }
        Ok(handle)
    }

    pub fn handle(&self) -> Option<RuntimeHandle> {
        self.handle
            .lock()
            .expect("runtime handle mutex poisoned")
            .clone()
    }

    pub async fn stop(&self) -> Result<()> {
        self.shutdown().await
    }

    pub async fn shutdown(&self) -> Result<()> {
        let Some(handle) = self.handle() else {
            self.state.mark_stopped();
            return Ok(());
        };
        handle.shutdown().await?;
        let join = self
            .join
            .lock()
            .expect("runtime join mutex poisoned")
            .take();
        if let Some(join) = join {
            let _ = join.await;
        }
        Ok(())
    }
}

impl RuntimeHandle {
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn subscribe(&self) -> broadcast::Receiver<RuntimeNotification> {
        self.notifications.subscribe()
    }

    pub async fn list_sessions(&self) -> Result<Vec<SessionSummary>> {
        self.data_home.list_sessions().await
    }

    pub async fn get_session(&self, session_id: &str) -> Result<Option<SessionSummary>> {
        Ok(self
            .data_home
            .list_sessions()
            .await?
            .into_iter()
            .find(|session| session.id == session_id))
    }

    pub async fn load_chat_timeline(
        &self,
        session_id: &str,
        after_seq: Option<i64>,
        limit: i64,
    ) -> Result<Vec<ChatItemRecord>> {
        self.run_log.flush().await;
        self.data_home
            .load_chat_timeline(session_id, after_seq, limit)
            .await
    }

    pub async fn load_tool_call(&self, tool_call_id: i64) -> Result<Option<ToolCallRecord>> {
        self.run_log.load_tool_call(tool_call_id).await
    }

    pub async fn load_stream_chunks(
        &self,
        item_id: i64,
        after_chunk_seq: Option<i64>,
    ) -> Result<Vec<StreamChunkRecord>> {
        self.run_log
            .load_stream_chunks(item_id, after_chunk_seq)
            .await
    }

    pub async fn set_model(&self, model_id: impl Into<String>) -> Result<()> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(RuntimeCommand::SetModel {
                model_id: model_id.into(),
                reply: reply_tx,
            })
            .await
            .map_err(|_| anyhow!("AgentRuntime is stopped"))?;
        reply_rx
            .await
            .map_err(|_| anyhow!("AgentRuntime dropped set_model response"))?
    }

    pub async fn send_input(&self, input: impl Into<String>, max_turns: usize) -> Result<RunId> {
        self.state.begin_run()?;
        let run_id = new_run_id();
        let (started_tx, started_rx) = oneshot::channel();
        if self
            .tx
            .send(RuntimeCommand::SendInput {
                run_id: run_id.clone(),
                input: input.into(),
                max_turns,
                started: started_tx,
                finished: None,
            })
            .await
            .is_err()
        {
            self.state.finish_run();
            return Err(anyhow!("AgentRuntime is stopped"));
        }
        match started_rx.await {
            Ok(Ok(run_id)) => Ok(run_id),
            Ok(Err(exc)) => {
                self.state.finish_run();
                Err(exc)
            }
            Err(_) => {
                self.state.finish_run();
                Err(anyhow!("AgentRuntime dropped send_input response"))
            }
        }
    }

    pub async fn send_input_and_wait(
        &self,
        input: impl Into<String>,
        max_turns: usize,
    ) -> Result<AgentRunResult> {
        self.state.begin_run()?;
        let run_id = new_run_id();
        let (started_tx, started_rx) = oneshot::channel();
        let (finished_tx, finished_rx) = oneshot::channel();
        if self
            .tx
            .send(RuntimeCommand::SendInput {
                run_id,
                input: input.into(),
                max_turns,
                started: started_tx,
                finished: Some(finished_tx),
            })
            .await
            .is_err()
        {
            self.state.finish_run();
            return Err(anyhow!("AgentRuntime is stopped"));
        }
        match started_rx.await {
            Ok(Ok(_run_id)) => {}
            Ok(Err(exc)) => {
                self.state.finish_run();
                return Err(exc);
            }
            Err(_) => {
                self.state.finish_run();
                return Err(anyhow!("AgentRuntime dropped send_input response"));
            }
        }
        finished_rx.await.map_err(|_| {
            self.state.finish_run();
            anyhow!("Agent run was interrupted or the runtime stopped")
        })?
    }

    pub async fn interrupt(&self) -> Result<()> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(RuntimeCommand::Interrupt { reply: reply_tx })
            .await
            .map_err(|_| anyhow!("AgentRuntime is stopped"))?;
        reply_rx
            .await
            .map_err(|_| anyhow!("AgentRuntime dropped interrupt response"))?
    }

    pub async fn stop(&self) -> Result<()> {
        self.shutdown().await
    }

    async fn shutdown(&self) -> Result<()> {
        match self.state.lifecycle() {
            RuntimeLifecycle::Idle => {
                self.state.mark_stopped();
                Ok(())
            }
            RuntimeLifecycle::Starting => Err(anyhow!("AgentRuntime is starting")),
            RuntimeLifecycle::Started => {
                if !self.state.stop_cas() {
                    return Err(anyhow!("AgentRuntime stop state changed unexpectedly"));
                }
                let (reply_tx, reply_rx) = oneshot::channel();
                if self
                    .tx
                    .send(RuntimeCommand::Shutdown { reply: reply_tx })
                    .await
                    .is_err()
                {
                    self.state.mark_stopped();
                    return Ok(());
                }
                reply_rx
                    .await
                    .map_err(|_| anyhow!("AgentRuntime dropped shutdown response"))?
            }
            RuntimeLifecycle::Stopping | RuntimeLifecycle::Stopped => Ok(()),
        }
    }
}

async fn build_runtime_inner(
    launch_dir: &Path,
    options: AgentRuntimeOptions,
    notifications: broadcast::Sender<RuntimeNotification>,
) -> Result<RuntimeInner> {
    let exe_dir = current_exe_dir()?;
    let data_home_path = resolve_data_home(launch_dir, options.data_home.as_deref())?;
    let data_home = DataHome::open(data_home_path).await?;
    let workspace_arg = options
        .workspace
        .as_deref()
        .map(|path| resolve_cli_path(launch_dir, Some(path)));
    let session_id_arg = options
        .session
        .as_deref()
        .map(|id| normalize_session_id(Some(id)))
        .transpose()?;
    let runtime_session = data_home
        .prepare_runtime_session(
            session_id_arg.as_deref(),
            options.session_name.as_deref(),
            workspace_arg,
        )
        .await?;
    let workspace = runtime_session.workspace.clone();
    tokio::fs::create_dir_all(&workspace).await?;
    let workspace = normalize_windows_verbatim_path(tokio::fs::canonicalize(&workspace).await?);
    let data_home_config = data_home.root().join("config.yaml");
    let config_override =
        if options.config.is_none() && tokio::fs::try_exists(&data_home_config).await? {
            Some(data_home_config.as_path())
        } else {
            options.config.as_deref()
        };
    let config_path = resolve_config_path(launch_dir, &workspace, config_override).await?;
    let config_dir = config_path.parent().unwrap_or(launch_dir).to_path_buf();
    let session_id = runtime_session.session_id.clone();
    let session_dir = runtime_session.session_dir.clone();
    let private_dir = runtime_session.private_dir.clone();
    let process_dir = runtime_session.process_dir.clone();
    let base_template = ConfigTemplateContext {
        data_home: data_home.root().to_path_buf(),
        workspace: workspace.clone(),
        config_dir: config_dir.clone(),
        exe_dir,
        session_id: session_id.clone(),
        private_dir: private_dir.clone(),
        session_dir: session_dir.clone(),
        process_dir: process_dir.clone(),
    };
    let app_config = load_app_config_with_context(&config_path, base_template.clone()).await?;
    let private_dir = normalize_windows_verbatim_path(tokio::fs::canonicalize(&private_dir).await?);
    let run_log = RunLog::init(&session_dir.join("session.sqlite")).await?;
    let session_store = SessionStore::create(session_dir.clone()).await?;

    let log_context = Arc::new(StdMutex::new(RuntimeLogContext {
        phase: "main".to_string(),
        ..Default::default()
    }));

    let stream_text = merge_stream_callback(
        options.stream_text,
        run_log.clone(),
        session_id.clone(),
        notifications.clone(),
        log_context.clone(),
        "assistant",
    );
    let stream_thinking = merge_stream_callback(
        options.stream_thinking,
        run_log.clone(),
        session_id.clone(),
        notifications.clone(),
        log_context.clone(),
        "reasoning",
    );
    let model_callbacks = ModelCallbacks {
        stream_text,
        stream_thinking,
    };
    let resolved_model =
        resolve_startup_model(&data_home, &session_id, &app_config.agent.model).await?;
    let (model, model_profile) = create_model_client(&resolved_model, &model_callbacks).await?;

    let pfs_runtime = PfsToolRuntime::create(workspace.clone(), process_dir.clone()).await?;
    let registry =
        load_configured_tools(base_template, pfs_runtime.clone(), &app_config.tools).await?;
    let private_dir = PrivateDir::create(private_dir.clone()).await?;
    let event_handler = Some(runtime_event_handler(
        run_log.clone(),
        session_id.clone(),
        notifications,
        log_context.clone(),
        options.on_event,
    ));

    let factory = AgentFactory::create(AgentRuntimeConfig {
        model,
        model_profile: Some(model_profile),
        tool_registry: Some(registry),
        private_dir: Some(private_dir),
        private_dir_base: None,
        private_dir_id: "main".into(),
        session_store: Some(session_store.clone()),
        on_event: event_handler,
        enable_virtual_tools: true,
        context_budget_fraction: app_config.agent.context_budget_fraction,
        context_slack_tokens: 256,
        override_max_prompt_tokens: None,
        rebuild_budget: RebuildBudget {
            target_chars: app_config.agent.rebuilder.target_chars,
            hard_max_chars: app_config.agent.rebuilder.hard_max_chars,
            max_builder_turns: app_config.agent.rebuilder.max_builder_turns,
            artifacts: app_config.agent.rebuilder.artifacts.clone(),
            schema: app_config.agent.rebuilder.schema.clone(),
        },
        workspace_root: Some(workspace.clone()),
        app_config: Some(app_config.clone()),
        max_facts: Some(app_config.agent.max_facts),
    })
    .await?;

    let context = if let Some(mut restored) = session_store
        .load_context(Some(app_config.agent.max_facts))
        .await?
    {
        restored.set_workspace(workspace.to_string_lossy().replace('\\', "/"));
        restored
    } else {
        factory.create_context(
            &app_config.agent.system_prompt,
            &app_config.agent.identity,
            app_config.agent.rules.clone(),
        )
    };
    let agent = AutonomousAgent::with_reboot_state(
        factory.clone(),
        factory.create_execution_agent(context),
        0,
        0,
    );

    Ok(RuntimeInner {
        agent: Arc::new(Mutex::new(agent)),
        factory,
        data_home,
        run_log,
        session_id,
        pfs_runtime,
        log_context,
        model_callbacks,
    })
}

async fn runtime_actor(
    inner: RuntimeInner,
    mut rx: mpsc::Receiver<RuntimeCommand>,
    tx: mpsc::Sender<RuntimeCommand>,
    notifications: broadcast::Sender<RuntimeNotification>,
    state: Arc<RuntimeState>,
) {
    let session_id = inner.session_id.clone();
    let stop_guard = scopeguard::guard(
        (state.clone(), notifications.clone(), session_id.clone()),
        |(state, notifications, session_id)| {
            if state.mark_stopped() {
                let _ = notifications.send(RuntimeNotification::Stopped { session_id });
            }
        },
    );

    let _ = notifications.send(RuntimeNotification::Started {
        session_id: inner.session_id.clone(),
    });
    let mut active: Option<ActiveRun> = None;
    let mut pending_model_id: Option<String> = None;
    while let Some(command) = rx.recv().await {
        match command {
            RuntimeCommand::SendInput {
                run_id,
                input,
                max_turns,
                started,
                finished,
            } => {
                if !matches!(state.lifecycle(), RuntimeLifecycle::Started) {
                    state.finish_run();
                    let err = anyhow!("AgentRuntime is not running");
                    let _ = started.send(Err(err));
                    if let Some(finished) = finished {
                        let _ = finished.send(Err(anyhow!("AgentRuntime is not running")));
                    }
                    continue;
                }
                if active.is_some() {
                    let err = anyhow!("AgentRuntime is busy running another input");
                    let _ = started.send(Err(err));
                    if let Some(finished) = finished {
                        let _ = finished.send(Err(anyhow!("AgentRuntime is busy")));
                    }
                    continue;
                }
                active = Some(
                    start_run(
                        &inner,
                        tx.clone(),
                        notifications.clone(),
                        run_id,
                        input,
                        max_turns,
                        started,
                        finished,
                    )
                    .await,
                );
            }
            RuntimeCommand::RunFinished {
                run_id,
                result,
                finished,
            } => {
                if active.as_ref().map(|run| run.run_id.as_str()) != Some(run_id.as_str()) {
                    continue;
                }
                active = None;
                finish_run(&inner, &notifications, &state, run_id, result, finished).await;
                if let Some(model_id) = pending_model_id.take()
                    && let Err(exc) = apply_model_selection(&inner, &model_id).await
                {
                    let _ = notifications.send(RuntimeNotification::Error {
                        session_id: inner.session_id.clone(),
                        message: format!("Failed to apply pending model: {exc:#}"),
                    });
                }
            }
            RuntimeCommand::Interrupt { reply } => {
                if let Some(run) = active.as_ref() {
                    run.stop_requested.store(true, Ordering::Release);
                    let _ = notifications.send(RuntimeNotification::AgentEvent {
                        session_id: inner.session_id.clone(),
                        event_type: "stop_requested".into(),
                    });
                    notify_data_changed(
                        &notifications,
                        &inner.session_id,
                        Some("run"),
                        Some(run.run_id.clone()),
                        None,
                    );
                }
                let _ = reply.send(Ok(()));
            }
            RuntimeCommand::SetModel { model_id, reply } => {
                let result = inner
                    .data_home
                    .set_session_model(&inner.session_id, &model_id)
                    .await;
                match result {
                    Ok(()) if active.is_some() => {
                        pending_model_id = Some(model_id);
                        let _ = reply.send(Ok(()));
                    }
                    Ok(()) => {
                        let result = apply_model_selection(&inner, &model_id).await;
                        let _ = reply.send(result);
                    }
                    Err(exc) => {
                        let _ = reply.send(Err(exc));
                    }
                }
            }
            RuntimeCommand::Shutdown { reply } => {
                if let Some(run) = active.take() {
                    run.join.abort();
                    let _ = run.join.await;
                    interrupt_run(&inner, &notifications, &state, run.run_id, "shutdown").await;
                }
                inner.pfs_runtime.shutdown_graceful().await;
                let _ = reply.send(Ok(()));
                break;
            }
        }
    }

    if let Some(run) = active.take() {
        run.join.abort();
        let _ = run.join.await;
        interrupt_run(
            &inner,
            &notifications,
            &state,
            run.run_id,
            "runtime stopped",
        )
        .await;
    }
    inner.pfs_runtime.shutdown_graceful().await;
    drop(stop_guard);
}

#[allow(clippy::too_many_arguments)]
async fn start_run(
    inner: &RuntimeInner,
    tx: mpsc::Sender<RuntimeCommand>,
    notifications: broadcast::Sender<RuntimeNotification>,
    run_id: RunId,
    input: String,
    max_turns: usize,
    started: oneshot::Sender<Result<RunId>>,
    finished: Option<oneshot::Sender<Result<AgentRunResult>>>,
) -> ActiveRun {
    let generation_id = inner.agent.lock().await.generation_id() as i64;
    inner.run_log.start_session(
        &inner.session_id,
        &input,
        inner.factory.private_dir_id(),
        generation_id,
    );
    let _ = inner
        .data_home
        .update_session_run_started(
            &inner.session_id,
            &input,
            inner.factory.private_dir_id(),
            generation_id,
        )
        .await;
    inner.run_log.event(EventRecord {
        session_id: inner.session_id.clone(),
        run_id: run_id.clone(),
        event_type: "user_message".into(),
        turn: Some(1),
        generation_id,
        reboot_depth: 0,
        phase: "main".into(),
        payload: json!({"text": input}),
    });
    let _ = notifications.send(RuntimeNotification::RunStarted {
        session_id: inner.session_id.clone(),
        run_id: run_id.clone(),
    });
    notify_data_changed(
        &notifications,
        &inner.session_id,
        Some("run"),
        Some(run_id.clone()),
        None,
    );
    let _ = started.send(Ok(run_id.clone()));

    let agent = inner.agent.clone();
    let task_run_id = run_id.clone();
    let stop_requested = Arc::new(AtomicBool::new(false));
    let task_stop_requested = stop_requested.clone();
    {
        let mut context = inner
            .log_context
            .lock()
            .expect("runtime log context mutex poisoned");
        context.run_id = Some(run_id.clone());
        context.turn = None;
        context.generation_id = generation_id;
        context.reboot_depth = 0;
        context.phase = "main".into();
    }
    let join = tokio::spawn(async move {
        let result = agent
            .lock()
            .await
            .run_with_stop(&input, max_turns, Some(task_stop_requested))
            .await;
        let _ = tx
            .send(RuntimeCommand::RunFinished {
                run_id: task_run_id,
                result,
                finished,
            })
            .await;
    });

    ActiveRun {
        run_id,
        join,
        stop_requested,
    }
}

async fn finish_run(
    inner: &RuntimeInner,
    notifications: &broadcast::Sender<RuntimeNotification>,
    state: &RuntimeState,
    run_id: RunId,
    result: crate::Result<AgentRunResult>,
    finished: Option<oneshot::Sender<Result<AgentRunResult>>>,
) {
    match result {
        Ok(result) => {
            let (status_text, notification_status) = match result.status {
                AgentRunStatus::Completed | AgentRunStatus::MaxTurns => {
                    ("completed", RunStatus::Completed)
                }
                AgentRunStatus::StopRequested => ("interrupted", RunStatus::Interrupted),
            };
            let event_type = if result.status == AgentRunStatus::StopRequested {
                "run_interrupted"
            } else {
                "run_finished"
            };
            inner.run_log.event(EventRecord {
                session_id: inner.session_id.clone(),
                run_id: run_id.clone(),
                event_type: event_type.into(),
                turn: None,
                generation_id: inner.agent.lock().await.generation_id() as i64,
                reboot_depth: 0,
                phase: "main".into(),
                payload: json!({"status": status_text, "agent_status": result.status}),
            });
            inner.run_log.end_session(&inner.session_id, status_text);
            let _ = inner
                .data_home
                .update_session_status(&inner.session_id, status_text)
                .await;
            inner.run_log.flush().await;
            let final_answer = if result.final_answer.trim().is_empty() {
                None
            } else {
                Some(result.final_answer.clone())
            };
            let _ = notifications.send(RuntimeNotification::RunFinished {
                session_id: inner.session_id.clone(),
                run_id: run_id.clone(),
                status: notification_status,
                final_answer,
            });
            notify_data_changed(
                notifications,
                &inner.session_id,
                Some("run"),
                Some(run_id.clone()),
                None,
            );
            if let Some(finished) = finished {
                let _ = finished.send(Ok(result));
            }
            clear_log_context(&inner.log_context, &run_id);
            state.finish_run();
        }
        Err(exc) => {
            inner.run_log.event(EventRecord {
                session_id: inner.session_id.clone(),
                run_id: run_id.clone(),
                event_type: "run_error".into(),
                turn: None,
                generation_id: inner.agent.lock().await.generation_id() as i64,
                reboot_depth: 0,
                phase: "main".into(),
                payload: json!({"status": "error", "message": exc.to_string()}),
            });
            inner.run_log.end_session(&inner.session_id, "error");
            let _ = inner
                .data_home
                .update_session_status(&inner.session_id, "error")
                .await;
            inner.run_log.flush().await;
            let message = exc.to_string();
            let _ = notifications.send(RuntimeNotification::RunFinished {
                session_id: inner.session_id.clone(),
                run_id: run_id.clone(),
                status: RunStatus::Error,
                final_answer: None,
            });
            let _ = notifications.send(RuntimeNotification::Error {
                session_id: inner.session_id.clone(),
                message: message.clone(),
            });
            notify_data_changed(
                notifications,
                &inner.session_id,
                Some("run"),
                Some(run_id.clone()),
                None,
            );
            if let Some(finished) = finished {
                let _ = finished.send(Err(exc.into()));
            }
            clear_log_context(&inner.log_context, &run_id);
            state.finish_run();
        }
    }
}

async fn resolve_startup_model(
    data_home: &DataHome,
    session_id: &str,
    config_model: &ModelRefConfig,
) -> Result<ResolvedModelConfig> {
    if let Some(model_id) = data_home.session_model_id(session_id).await? {
        return data_home.resolve_model(&model_id).await;
    }
    match config_model {
        ModelRefConfig::None => {
            anyhow::bail!(
                "no model configured; add a model in the desktop model manager and select it in config.yaml"
            );
        }
        ModelRefConfig::Id(model_id) => {
            let resolved = data_home.resolve_model(model_id).await?;
            data_home.set_session_model(session_id, model_id).await?;
            Ok(resolved)
        }
        ModelRefConfig::Inline(model) => {
            let model_id = data_home.upsert_inline_model(model).await?;
            data_home.set_session_model(session_id, &model_id).await?;
            data_home.resolve_inline_model(model).await
        }
    }
}

async fn apply_model_selection(inner: &RuntimeInner, model_id: &str) -> Result<()> {
    let resolved = inner.data_home.resolve_model(model_id).await?;
    let (model, profile) = create_model_client(&resolved, &inner.model_callbacks).await?;
    inner.agent.lock().await.set_model(model, profile).await;
    Ok(())
}

async fn create_model_client(
    resolved: &ResolvedModelConfig,
    callbacks: &ModelCallbacks,
) -> Result<(ModelClient, ModelProfile)> {
    let api_key = resolved.key.trim().to_string();
    let model = ModelClient::new(
        resolved.base_url.clone(),
        api_key,
        resolved.api_model.clone(),
        ModelClientOptions {
            max_retries: resolved.max_retries,
            stream: true,
            parallel_tool_calls: resolved.parallel_tool_calls,
            on_stream_text: callbacks.stream_text.clone(),
            on_stream_thinking_delta: callbacks.stream_thinking.clone(),
        },
    );
    let profile = ModelProfile::new(
        resolved.api_model.clone(),
        resolved.max_context_tokens,
        resolved.max_completion_tokens,
    )?;
    Ok((model, profile))
}

async fn interrupt_run(
    inner: &RuntimeInner,
    notifications: &broadcast::Sender<RuntimeNotification>,
    state: &RuntimeState,
    run_id: RunId,
    status_text: &str,
) {
    inner.run_log.event(EventRecord {
        session_id: inner.session_id.clone(),
        run_id: run_id.clone(),
        event_type: "run_interrupted".into(),
        turn: None,
        generation_id: inner.agent.lock().await.generation_id() as i64,
        reboot_depth: 0,
        phase: "main".into(),
        payload: json!({"status": status_text}),
    });
    inner.run_log.end_session(&inner.session_id, status_text);
    let _ = inner
        .data_home
        .update_session_status(&inner.session_id, status_text)
        .await;
    inner.run_log.flush().await;
    let _ = notifications.send(RuntimeNotification::RunFinished {
        session_id: inner.session_id.clone(),
        run_id: run_id.clone(),
        status: RunStatus::Interrupted,
        final_answer: None,
    });
    notify_data_changed(
        notifications,
        &inner.session_id,
        Some("run"),
        Some(run_id.clone()),
        None,
    );
    clear_log_context(&inner.log_context, &run_id);
    state.finish_run();
}

fn clear_log_context(context: &Arc<StdMutex<RuntimeLogContext>>, run_id: &str) {
    let mut context = context.lock().expect("runtime log context mutex poisoned");
    if context.run_id.as_deref() == Some(run_id) {
        *context = RuntimeLogContext {
            phase: "main".to_string(),
            ..Default::default()
        };
    }
}

fn runtime_event_handler(
    run_log: RunLog,
    session_id: String,
    notifications: broadcast::Sender<RuntimeNotification>,
    log_context: Arc<StdMutex<RuntimeLogContext>>,
    external: Option<crate::agent::EventHandler>,
) -> crate::agent::EventHandler {
    Arc::new(move |event: &str, data: Value| {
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
        let run_id = {
            let mut context = log_context
                .lock()
                .expect("runtime log context mutex poisoned");
            if event == "model_call" {
                context.turn = turn;
                context.generation_id = generation_id;
                context.reboot_depth = reboot_depth;
                context.phase = phase.clone();
            }
            context
                .run_id
                .clone()
                .or_else(|| {
                    data.get("run_id")
                        .and_then(Value::as_str)
                        .map(ToString::to_string)
                })
                .unwrap_or_else(|| "unknown".to_string())
        };
        run_log.event(EventRecord {
            session_id: session_id.clone(),
            run_id,
            event_type: event.to_string(),
            turn,
            generation_id,
            reboot_depth,
            phase,
            payload: data.clone(),
        });
        let _ = notifications.send(RuntimeNotification::AgentEvent {
            session_id: session_id.clone(),
            event_type: event.to_string(),
        });
        notify_data_changed(&notifications, &session_id, Some(event), None, None);
        if let Some(external) = &external {
            external(event, data);
        }
    })
}

fn merge_stream_callback(
    external: Option<StreamCallback>,
    run_log: RunLog,
    session_id: String,
    notifications: broadcast::Sender<RuntimeNotification>,
    log_context: Arc<StdMutex<RuntimeLogContext>>,
    kind: &'static str,
) -> Option<StreamCallback> {
    Some(Arc::new(move |delta: &str| {
        let context = log_context
            .lock()
            .expect("runtime log context mutex poisoned")
            .clone();
        let Some(run_id) = context.run_id else {
            if let Some(external) = &external {
                external(delta);
            }
            return;
        };
        run_log.stream_chunk(StreamChunkEvent {
            session_id: session_id.clone(),
            run_id,
            kind: kind.to_string(),
            content: delta.to_string(),
            turn: context.turn,
            generation_id: context.generation_id,
            reboot_depth: context.reboot_depth,
            phase: if context.phase.trim().is_empty() {
                "main".to_string()
            } else {
                context.phase
            },
        });
        notify_data_changed(&notifications, &session_id, Some(kind), None, None);
        if let Some(external) = &external {
            external(delta);
        }
    }))
}

fn notify_data_changed(
    notifications: &broadcast::Sender<RuntimeNotification>,
    session_id: &str,
    entity_kind: Option<&str>,
    entity_id: Option<String>,
    seq: Option<i64>,
) {
    let _ = notifications.send(RuntimeNotification::DataChanged {
        session_id: session_id.to_string(),
        entity_kind: entity_kind.map(ToString::to_string),
        entity_id,
        seq,
    });
}

fn new_run_id() -> RunId {
    Uuid::new_v4().simple().to_string()
}
