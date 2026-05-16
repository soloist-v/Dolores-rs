use crate::agent::{
    AgentFactory, AgentRunResult, AgentRuntimeConfig, AutonomousAgent, RebuildBudget,
};
use crate::config::{
    ConfigTemplateContext, load_app_config_with_context, normalize_windows_verbatim_path,
};
use crate::model::{ModelClient, ModelClientOptions, ModelProfile, StreamCallback};
use crate::storage::{
    ChatItemRecord, EventRecord, PrivateDir, RunLog, SessionStore, SessionSummary,
    StreamChunkRecord, ToolCallRecord,
};
use crate::tools::{PfsToolRuntime, load_configured_tools};
use crate::utils::paths::{
    current_exe_dir, normalize_session_id, resolve_cli_path, resolve_config_path,
};
use anyhow::{Context, Result, anyhow};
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
    pub workspace: Option<PathBuf>,
    pub config: Option<PathBuf>,
    pub session: Option<String>,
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
    run_log: RunLog,
    state: Arc<RuntimeState>,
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
    run_log: RunLog,
    session_id: String,
    pfs_runtime: PfsToolRuntime,
}

struct ActiveRun {
    run_id: RunId,
    join: JoinHandle<()>,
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
        self.run_log.list_sessions().await
    }

    pub async fn get_session(&self, session_id: &str) -> Result<Option<SessionSummary>> {
        self.run_log.get_session(session_id).await
    }

    pub async fn load_chat_timeline(
        &self,
        session_id: &str,
        after_seq: Option<i64>,
        limit: i64,
    ) -> Result<Vec<ChatItemRecord>> {
        self.run_log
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
    let workspace = resolve_cli_path(launch_dir, options.workspace.as_deref());
    tokio::fs::create_dir_all(&workspace).await?;
    let workspace = normalize_windows_verbatim_path(tokio::fs::canonicalize(&workspace).await?);
    let config_path =
        resolve_config_path(launch_dir, &workspace, options.config.as_deref()).await?;
    let config_dir = config_path.parent().unwrap_or(launch_dir).to_path_buf();
    let exe_dir = current_exe_dir()?;
    let session_id = normalize_session_id(options.session.as_deref())?;
    let session_dir = workspace
        .join(".dolores")
        .join("sessions")
        .join(&session_id);
    tokio::fs::create_dir_all(&session_dir).await?;
    let session_dir = normalize_windows_verbatim_path(tokio::fs::canonicalize(&session_dir).await?);
    let private_dir = session_dir.join("private");
    let process_dir = session_dir.join("processes");
    let base_template = ConfigTemplateContext {
        workspace: workspace.clone(),
        config_dir: config_dir.clone(),
        exe_dir,
        session_id: session_id.clone(),
        private_dir: private_dir.clone(),
        session_dir: session_dir.clone(),
        process_dir: process_dir.clone(),
    };
    let app_config = load_app_config_with_context(&config_path, base_template.clone()).await?;
    let key_path = PathBuf::from(&app_config.api.key_file);
    let api_key = tokio::fs::read_to_string(&key_path)
        .await
        .with_context(|| {
            format!(
                "API key file not found or unreadable at {}",
                key_path.display()
            )
        })?
        .trim()
        .to_string();
    tokio::fs::create_dir_all(&private_dir).await?;
    let private_dir = normalize_windows_verbatim_path(tokio::fs::canonicalize(&private_dir).await?);
    let sqlite_path = PathBuf::from(&app_config.observability.sqlite_path);
    let run_log = RunLog::init(&sqlite_path).await?;
    let session_store = SessionStore::create(session_dir.clone()).await?;

    let stream_text = merge_stream_callback(
        options.stream_text,
        run_log.clone(),
        session_id.clone(),
        notifications.clone(),
        "assistant",
    );
    let stream_thinking = merge_stream_callback(
        options.stream_thinking,
        run_log.clone(),
        session_id.clone(),
        notifications.clone(),
        "thinking",
    );

    let model = ModelClient::new(
        app_config.api.base_url.clone(),
        api_key,
        app_config.llm.model.clone(),
        ModelClientOptions {
            max_retries: app_config.llm.max_retries,
            stream: true,
            parallel_tool_calls: app_config.llm.parallel_tool_calls,
            on_stream_text: stream_text,
            on_stream_thinking_delta: stream_thinking,
        },
    );
    let model_profile = ModelProfile::new(
        app_config.llm.model.clone(),
        app_config.llm.max_context_tokens,
        app_config.llm.max_completion_tokens,
    )?;

    let pfs_runtime = PfsToolRuntime::create(workspace.clone(), process_dir.clone()).await?;
    let registry =
        load_configured_tools(base_template, pfs_runtime.clone(), &app_config.tools).await?;
    let private_dir = PrivateDir::create(private_dir.clone()).await?;
    let event_handler = Some(runtime_event_handler(
        run_log.clone(),
        session_id.clone(),
        notifications,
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
        run_log,
        session_id,
        pfs_runtime,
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
            }
            RuntimeCommand::Interrupt { reply } => {
                if let Some(run) = active.take() {
                    run.join.abort();
                    let _ = run.join.await;
                    interrupt_run(&inner, &notifications, &state, run.run_id, "interrupted").await;
                }
                let _ = reply.send(Ok(()));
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
    inner.run_log.event(EventRecord {
        session_id: inner.session_id.clone(),
        event_type: "user_message".into(),
        turn: None,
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
    let join = tokio::spawn(async move {
        let result = agent.lock().await.run(&input, max_turns).await;
        let _ = tx
            .send(RuntimeCommand::RunFinished {
                run_id: task_run_id,
                result,
                finished,
            })
            .await;
    });

    ActiveRun { run_id, join }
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
            inner.run_log.end_session(&inner.session_id, "completed");
            inner.run_log.flush().await;
            let final_answer = if result.final_answer.trim().is_empty() {
                None
            } else {
                Some(result.final_answer.clone())
            };
            let _ = notifications.send(RuntimeNotification::RunFinished {
                session_id: inner.session_id.clone(),
                run_id: run_id.clone(),
                status: RunStatus::Completed,
                final_answer,
            });
            notify_data_changed(
                notifications,
                &inner.session_id,
                Some("run"),
                Some(run_id),
                None,
            );
            if let Some(finished) = finished {
                let _ = finished.send(Ok(result));
            }
            state.finish_run();
        }
        Err(exc) => {
            inner.run_log.end_session(&inner.session_id, "error");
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
                Some(run_id),
                None,
            );
            if let Some(finished) = finished {
                let _ = finished.send(Err(exc.into()));
            }
            state.finish_run();
        }
    }
}

async fn interrupt_run(
    inner: &RuntimeInner,
    notifications: &broadcast::Sender<RuntimeNotification>,
    state: &RuntimeState,
    run_id: RunId,
    status_text: &str,
) {
    inner.run_log.end_session(&inner.session_id, status_text);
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
        Some(run_id),
        None,
    );
    state.finish_run();
}

fn runtime_event_handler(
    run_log: RunLog,
    session_id: String,
    notifications: broadcast::Sender<RuntimeNotification>,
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
        run_log.event(EventRecord {
            session_id: session_id.clone(),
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
    kind: &'static str,
) -> Option<StreamCallback> {
    Some(Arc::new(move |delta: &str| {
        run_log.stream_chunk(&session_id, kind, delta);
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
