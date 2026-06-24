use crate::agent::{AgentHandle, AgentManager};
use crate::runtime::{AgentRuntimeOptions, build_runtime_inner_with_manager_and_notifier};
use crate::storage::{
    ChatItemRecord, DataHome, RunLogNotification, RunLogNotifier, RuntimeSessionPaths,
    SessionStatus, SessionSummary, ToolCallRecord,
};
use anyhow::{Context, Result, anyhow};
use rig_core::{OneOrMany, message::UserContent};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{Mutex, broadcast};

#[derive(Clone)]
pub struct CoreService {
    inner: Arc<Mutex<CoreServiceInner>>,
    notifications: broadcast::Sender<ServiceNotification>,
}

struct CoreServiceInner {
    data_home: DataHome,
    agent_manager: AgentManager,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataChangedEvent {
    pub session_id: Option<String>,
    pub entity_kind: DataEntityKind,
    pub entity_id: Option<String>,
    pub seq: Option<i64>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DataEntityKind {
    SessionList,
    Session,
    Timeline,
    ChatItem,
    StreamChunk,
    ToolCall,
    Model,
    Settings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ServiceNotification {
    DataChanged(DataChangedEvent),
}

pub struct SendInputResult {
    pub session: CoreSessionSummary,
    pub sessions: Vec<CoreSessionSummary>,
    pub timeline: Vec<ChatItemRecord>,
}

pub struct OpenWorkspaceResult {
    pub session: CoreSessionSummary,
    pub sessions: Vec<CoreSessionSummary>,
    pub timeline: Vec<ChatItemRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentLiveStatus {
    Alive,
    Dead,
}

impl AgentLiveStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Alive => "alive",
            Self::Dead => "dead",
        }
    }
}

#[derive(Debug, Clone)]
pub struct CoreSessionSummary {
    pub session: SessionSummary,
    pub agent_live_status: AgentLiveStatus,
}

impl CoreService {
    pub fn new(data_home: DataHome) -> Self {
        let (notifications, _) = broadcast::channel(512);
        Self {
            inner: Arc::new(Mutex::new(CoreServiceInner {
                data_home,
                agent_manager: AgentManager::new(),
            })),
            notifications,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ServiceNotification> {
        self.notifications.subscribe()
    }

    pub async fn data_home(&self) -> DataHome {
        self.inner.lock().await.data_home.clone()
    }

    pub async fn list_sessions(&self) -> Result<Vec<CoreSessionSummary>> {
        let (data_home, agent_manager) = {
            let inner = self.inner.lock().await;
            (inner.data_home.clone(), inner.agent_manager.clone())
        };
        let sessions = reconcile_stale_running_sessions(
            &data_home,
            &agent_manager,
            data_home.list_sessions().await?,
        )
        .await?;
        Ok(sessions
            .into_iter()
            .map(|session| {
                let agent_live_status = if agent_manager
                    .get(agent_id_ref_for_session(&session.id))
                    .is_some()
                {
                    AgentLiveStatus::Alive
                } else {
                    AgentLiveStatus::Dead
                };
                CoreSessionSummary {
                    session,
                    agent_live_status,
                }
            })
            .collect())
    }

    pub async fn load_timeline(
        &self,
        session_id: &str,
        after_seq: Option<i64>,
        limit: i64,
    ) -> Result<Vec<ChatItemRecord>> {
        let data_home = self.data_home_after_runtime_flush(session_id).await;
        data_home
            .load_chat_timeline(session_id, after_seq, limit)
            .await
    }

    pub async fn load_timeline_before(
        &self,
        session_id: &str,
        before_seq: i64,
        limit: i64,
    ) -> Result<Vec<ChatItemRecord>> {
        let data_home = self.data_home_after_runtime_flush(session_id).await;
        data_home
            .load_chat_timeline_before(session_id, before_seq, limit)
            .await
    }

    pub async fn load_tool_call(
        &self,
        session_id: &str,
        tool_call_id: i64,
    ) -> Result<Option<ToolCallRecord>> {
        let data_home = self.data_home_after_runtime_flush(session_id).await;
        data_home.load_tool_call(session_id, tool_call_id).await
    }

    pub async fn send_input(
        &self,
        session_id: Option<String>,
        input: OneOrMany<UserContent>,
        _max_turns: usize,
    ) -> Result<SendInputResult> {
        let handle = self.handle_for_session(session_id).await?;
        let session_id = handle.id().to_string();
        handle.send_input(input).await?;
        let timeline = self
            .load_timeline(&session_id, None, 100)
            .await
            .with_context(|| format!("failed to load timeline for session {session_id}"))?;
        let (session, sessions) = self.session_and_sessions(&session_id).await?;
        Ok(SendInputResult {
            session,
            sessions,
            timeline,
        })
    }

    pub async fn open_workspace_session(
        &self,
        workspace: PathBuf,
        session_name: Option<&str>,
    ) -> Result<OpenWorkspaceResult> {
        let paths = {
            let data_home = self.data_home().await;
            data_home
                .prepare_runtime_session(None, session_name, Some(workspace))
                .await?
        };
        let session_id = paths.session_id.clone();
        self.handle_for_prepared_session(paths)
            .await
            .with_context(|| format!("failed to start runtime for session {session_id}"))?;
        let timeline = self
            .load_timeline(&session_id, None, 100)
            .await
            .with_context(|| format!("failed to load timeline for session {session_id}"))?;
        let (session, sessions) = self.session_and_sessions(&session_id).await?;
        self.notify_session_changed(&session_id, Some("open_workspace_session"));
        Ok(OpenWorkspaceResult {
            session,
            sessions,
            timeline,
        })
    }

    pub async fn interrupt_session(&self, session_id: &str) -> Result<()> {
        let handle = {
            let inner = self.inner.lock().await;
            inner
                .agent_manager
                .get(agent_id_ref_for_session(session_id))
        }
        .ok_or_else(|| anyhow!("No active agent for session: {session_id}"))?;
        handle.interrupt().await?;
        self.notify_session_changed(session_id, Some("interrupt_session"));
        self.notify_timeline_changed(session_id, Some("interrupt_session"));
        Ok(())
    }

    pub async fn shutdown(&self) {
        let agent_manager = {
            let inner = self.inner.lock().await;
            inner.agent_manager.clone()
        };
        agent_manager.stop_all().await;
    }

    async fn handle_for_session(&self, session_id: Option<String>) -> Result<AgentHandle> {
        if let Some(session_id) = session_id.as_deref() {
            let existing = {
                let inner = self.inner.lock().await;
                inner
                    .agent_manager
                    .get(agent_id_ref_for_session(session_id))
            };
            if let Some(handle) = existing {
                return Ok(handle);
            }
        }

        let data_home = self.data_home().await;
        let options = AgentRuntimeOptions {
            data_home: Some(data_home.root().to_path_buf()),
            session: session_id.clone(),
            ..Default::default()
        };
        let agent_manager = {
            let inner = self.inner.lock().await;
            inner.agent_manager.clone()
        };
        let launch_dir = std::env::current_dir().map_err(anyhow::Error::from)?;
        let runtime_inner = build_runtime_inner_with_manager_and_notifier(
            &launch_dir,
            options,
            Some(self.run_log_notifier()),
            agent_manager.clone(),
        )
        .await?;
        let runtime_session_id = runtime_inner.session_id.clone();
        if let Some(session_id) = session_id.as_deref()
            && session_id != runtime_session_id
        {
            return Err(anyhow!(
                "agent id {session_id} does not match session {runtime_session_id}",
            ));
        }
        let agent = Arc::try_unwrap(runtime_inner.agent)
            .map_err(|_| anyhow!("main agent is still shared during spawn"))?
            .into_inner();
        let handle = agent_manager.spawn(agent)?;
        Ok(handle)
    }

    async fn handle_for_prepared_session(&self, paths: RuntimeSessionPaths) -> Result<AgentHandle> {
        let session_id = paths.session_id;
        if let Some(handle) = {
            let inner = self.inner.lock().await;
            inner
                .agent_manager
                .get(agent_id_ref_for_session(&session_id))
        } {
            return Ok(handle);
        }
        self.handle_for_session(Some(session_id)).await
    }

    async fn session_and_sessions(
        &self,
        session_id: &str,
    ) -> Result<(CoreSessionSummary, Vec<CoreSessionSummary>)> {
        let sessions = self.list_sessions().await?;
        let session = sessions
            .iter()
            .find(|summary| summary.session.id == session_id)
            .cloned()
            .ok_or_else(|| anyhow!("Session was not found: {session_id}"))?;
        Ok((session, sessions))
    }

    async fn data_home_after_runtime_flush(&self, _session_id: &str) -> DataHome {
        self.inner.lock().await.data_home.clone()
    }

    fn notify_data_changed(&self, event: DataChangedEvent) {
        let _ = self
            .notifications
            .send(ServiceNotification::DataChanged(event));
    }

    fn notify_session_changed(&self, session_id: &str, reason: Option<&str>) {
        self.notify_data_changed(DataChangedEvent {
            session_id: Some(session_id.to_string()),
            entity_kind: DataEntityKind::Session,
            entity_id: Some(session_id.to_string()),
            seq: None,
            reason: reason.map(ToString::to_string),
        });
        self.notify_data_changed(DataChangedEvent {
            session_id: Some(session_id.to_string()),
            entity_kind: DataEntityKind::SessionList,
            entity_id: None,
            seq: None,
            reason: reason.map(ToString::to_string),
        });
    }

    fn notify_timeline_changed(&self, session_id: &str, reason: Option<&str>) {
        self.notify_data_changed(DataChangedEvent {
            session_id: Some(session_id.to_string()),
            entity_kind: DataEntityKind::Timeline,
            entity_id: None,
            seq: None,
            reason: reason.map(ToString::to_string),
        });
    }

    fn run_log_notifier(&self) -> RunLogNotifier {
        let notifications = self.notifications.clone();
        Arc::new(move |event: RunLogNotification| {
            for data_event in service_events_from_run_log_notification(event) {
                let _ = notifications.send(ServiceNotification::DataChanged(data_event));
            }
        })
    }
}

fn service_events_from_run_log_notification(event: RunLogNotification) -> Vec<DataChangedEvent> {
    let kind = data_entity_kind_from_run_log(event.entity_kind.as_deref(), &event.event_type);
    let reason = Some(event.event_type.clone());
    let mut events = vec![DataChangedEvent {
        session_id: Some(event.session_id.clone()),
        entity_kind: kind,
        entity_id: event.entity_id,
        seq: None,
        reason,
    }];
    if should_refresh_session_list_for_run_log_event(&event.event_type) {
        events.push(session_list_event(&event.session_id, &event.event_type));
    }
    events
}

fn should_refresh_session_list_for_run_log_event(event_type: &str) -> bool {
    matches!(
        event_type,
        "start_session" | "end_session" | "reset_from_user_chat_item"
    )
}

fn data_entity_kind_from_run_log(kind: Option<&str>, event_type: &str) -> DataEntityKind {
    match kind {
        Some("tool_call") => DataEntityKind::ToolCall,
        Some("session") | Some("run") => DataEntityKind::Session,
        Some("assistant") | Some("reasoning") | Some("timeline") => DataEntityKind::Timeline,
        Some("stream_chunk") => DataEntityKind::StreamChunk,
        _ => match event_type {
            "start_session" | "end_session" => DataEntityKind::Session,
            "tool_start" | "tool_result" => DataEntityKind::ToolCall,
            "assistant_delta" | "reasoning_delta" => DataEntityKind::StreamChunk,
            _ => DataEntityKind::Timeline,
        },
    }
}

fn session_list_event(session_id: &str, reason: &str) -> DataChangedEvent {
    DataChangedEvent {
        session_id: Some(session_id.to_string()),
        entity_kind: DataEntityKind::SessionList,
        entity_id: None,
        seq: None,
        reason: Some(reason.to_string()),
    }
}

fn agent_id_ref_for_session(session_id: &str) -> &str {
    session_id
}

async fn reconcile_stale_running_sessions(
    data_home: &DataHome,
    agent_manager: &AgentManager,
    sessions: Vec<SessionSummary>,
) -> Result<Vec<SessionSummary>> {
    let mut reconciled = Vec::with_capacity(sessions.len());
    for mut session in sessions {
        let has_live_agent = agent_manager
            .get(agent_id_ref_for_session(&session.id))
            .is_some();
        if session.status == SessionStatus::Running && !has_live_agent {
            data_home
                .update_session_status(&session.id, SessionStatus::Interrupted)
                .await?;
            session.status = SessionStatus::Interrupted;
        }
        reconciled.push(session);
    }
    Ok(reconciled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn list_sessions_reads_persisted_session_status() {
        let tmp = tempfile::tempdir().unwrap();
        let data_home = DataHome::open(tmp.path()).await.unwrap();
        data_home
            .prepare_runtime_session(Some("sid"), Some("test"), None)
            .await
            .unwrap();
        data_home
            .update_session_status("sid", SessionStatus::Completed)
            .await
            .unwrap();

        let service = CoreService::new(data_home);
        let sessions = service.list_sessions().await.unwrap();
        assert_eq!(sessions[0].session.status, SessionStatus::Completed);
        assert_eq!(sessions[0].agent_live_status, AgentLiveStatus::Dead);
    }

    #[tokio::test]
    async fn list_sessions_marks_stale_running_sessions_interrupted() {
        let tmp = tempfile::tempdir().unwrap();
        let data_home = DataHome::open(tmp.path()).await.unwrap();
        data_home
            .prepare_runtime_session(Some("sid"), Some("test"), None)
            .await
            .unwrap();
        data_home
            .update_session_status("sid", SessionStatus::Running)
            .await
            .unwrap();

        let service = CoreService::new(data_home.clone());
        let sessions = service.list_sessions().await.unwrap();
        assert_eq!(sessions[0].session.status, SessionStatus::Interrupted);
        assert_eq!(sessions[0].agent_live_status, AgentLiveStatus::Dead);

        let persisted = data_home.list_sessions().await.unwrap();
        assert_eq!(persisted[0].status, SessionStatus::Interrupted);
    }

    #[test]
    fn run_log_stream_notifications_do_not_refresh_session_list() {
        let events = service_events_from_run_log_notification(RunLogNotification {
            session_id: "sid".into(),
            event_type: "assistant_delta".into(),
            entity_kind: Some("assistant".into()),
            entity_id: None,
        });

        assert_eq!(events.len(), 1);
        assert_eq!(events[0].entity_kind, DataEntityKind::Timeline);
    }

    #[test]
    fn run_log_session_notifications_refresh_session_list() {
        let events = service_events_from_run_log_notification(RunLogNotification {
            session_id: "sid".into(),
            event_type: "start_session".into(),
            entity_kind: Some("session".into()),
            entity_id: None,
        });

        assert_eq!(events.len(), 2);
        assert!(
            events
                .iter()
                .any(|event| event.entity_kind == DataEntityKind::SessionList)
        );
    }
}
