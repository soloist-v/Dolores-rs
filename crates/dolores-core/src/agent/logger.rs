use crate::agent::{AgentRunResult, AgentRunStatus};
use crate::input::summarize_user_content;
use crate::storage::{DataHome, EventRecord, RunLog, SessionStatus, StreamChunkEvent};
use anyhow::Result;
use rig_core::message::UserContent;
use rig_core::OneOrMany;
use serde_json::json;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentLogRef {
    pub(crate) id: String,
    pub(crate) session_db_path: PathBuf,
    pub(crate) conversation_path: PathBuf,
}

#[derive(Debug, Clone, Default)]
struct AgentLogState {
    run_id: Option<String>,
    turn: Option<i64>,
    generation_id: i64,
    reboot_depth: i64,
    phase: String,
}

#[derive(Clone)]
pub(crate) struct AgentLogger {
    log_ref: AgentLogRef,
    run_log: RunLog,
    session_id: String,
    state: Arc<Mutex<AgentLogState>>,
    session_index: Option<AgentSessionIndex>,
}

#[derive(Clone)]
struct AgentSessionIndex {
    data_home: DataHome,
    session_id: String,
    private_dir_id: String,
}

impl AgentLogger {
    pub(crate) fn new(
        log_ref: AgentLogRef,
        run_log: RunLog,
        session_id: impl Into<String>,
    ) -> Self {
        Self {
            log_ref,
            run_log,
            session_id: session_id.into(),
            state: Arc::new(Mutex::new(AgentLogState {
                phase: "main".to_string(),
                ..Default::default()
            })),
            session_index: None,
        }
    }

    pub(crate) fn with_session_index(
        log_ref: AgentLogRef,
        run_log: RunLog,
        data_home: DataHome,
        session_id: impl Into<String>,
        private_dir_id: impl Into<String>,
    ) -> Self {
        let session_id = session_id.into();
        Self {
            log_ref,
            run_log,
            session_id: session_id.clone(),
            state: Arc::new(Mutex::new(AgentLogState {
                phase: "main".to_string(),
                ..Default::default()
            })),
            session_index: Some(AgentSessionIndex {
                data_home,
                session_id,
                private_dir_id: private_dir_id.into(),
            }),
        }
    }

    pub(crate) fn log_ref(&self) -> AgentLogRef {
        self.log_ref.clone()
    }

    pub(crate) fn context_rebuild_start(
        &self,
        generation_id: i64,
        reboot_depth: i64,
        reason: &str,
    ) {
        let run_id = self
            .current_run_id()
            .unwrap_or_else(|| "unknown".to_string());
        self.run_event_with_context(
            run_id,
            "context_rebuild_start",
            None,
            generation_id,
            reboot_depth,
            "rebuild",
            json!({
                "phase": "rebuild",
                "generation_id": generation_id,
                "reboot_depth": reboot_depth,
                "reason": reason,
            }),
        );
    }

    pub(crate) fn set_active_run(
        &self,
        run_id: impl Into<String>,
        generation_id: i64,
        reboot_depth: i64,
        phase: impl Into<String>,
    ) {
        let mut state = self.state.lock().expect("agent log state mutex poisoned");
        state.run_id = Some(run_id.into());
        state.turn = None;
        state.generation_id = generation_id;
        state.reboot_depth = reboot_depth;
        state.phase = normalized_phase(phase.into());
    }

    pub(crate) fn clear_active_run(&self, run_id: &str) {
        let mut state = self.state.lock().expect("agent log state mutex poisoned");
        if state.run_id.as_deref() == Some(run_id) {
            *state = AgentLogState {
                phase: "main".to_string(),
                ..Default::default()
            };
        }
    }

    pub(crate) fn active_run_id(&self) -> Option<String> {
        self.current_run_id()
    }

    pub(crate) fn user_message(
        &self,
        run_id: impl Into<String>,
        generation_id: i64,
        reboot_depth: i64,
        payload: serde_json::Value,
    ) {
        self.run_event_with_context(
            run_id.into(),
            "user_message",
            Some(1),
            generation_id,
            reboot_depth,
            "main",
            payload,
        );
    }

    pub(crate) fn turn_start(&self, turn: i64) {
        self.update_turn(turn);
        self.event("turn_start", Some(turn), json!({"turn": turn}));
    }

    pub(crate) fn model_call(&self, turn: i64, payload: serde_json::Value) {
        self.update_turn(turn);
        self.event("model_call", Some(turn), payload);
    }

    pub(crate) fn model_response(&self, turn: i64, payload: serde_json::Value) {
        self.event("model_response", Some(turn), payload);
    }

    pub(crate) fn turn_end(&self, turn: i64, payload: serde_json::Value) {
        self.event("turn_end", Some(turn), payload);
    }

    pub(crate) fn tool_start(&self, turn: Option<i64>, payload: serde_json::Value) {
        self.event("tool_start", turn.or_else(|| self.current_turn()), payload);
    }

    pub(crate) fn tool_result(&self, turn: Option<i64>, payload: serde_json::Value) {
        self.event("tool_result", turn.or_else(|| self.current_turn()), payload);
    }

    pub(crate) fn run_event(&self, event_type: impl Into<String>, payload: serde_json::Value) {
        self.event(event_type, None, payload);
    }

    pub(crate) async fn update_tool_call_metadata(
        &self,
        tool_call_id: impl Into<String>,
        tool_name: impl Into<String>,
        metadata: serde_json::Value,
    ) -> crate::Result<()> {
        self.run_log
            .update_tool_call_metadata(
                self.session_id.clone(),
                tool_call_id.into(),
                tool_name.into(),
                metadata,
            )
            .await?;
        Ok(())
    }

    pub(crate) fn assistant_delta(&self, content: &str) {
        self.stream_chunk("assistant", content);
    }

    pub(crate) fn reasoning_delta(&self, content: &str) {
        self.stream_chunk("reasoning", content);
    }

    pub(crate) async fn start_run(
        &self,
        run_id: &str,
        input: &OneOrMany<UserContent>,
    ) -> Result<()> {
        let generation_id = 0;
        let input_preview = summarize_user_content(input);
        if let Some(session) = &self.session_index {
            session
                .data_home
                .update_session_run_started(
                    &session.session_id,
                    &input_preview,
                    &session.private_dir_id,
                    generation_id,
                )
                .await?;
        }
        self.set_active_run(run_id.to_string(), generation_id, 0, "main");
        self.run_log.start_session(
            &self.session_id,
            &input_preview,
            self.private_dir_id(),
            generation_id,
        );
        self.user_message(
            run_id.to_string(),
            generation_id,
            0,
            json!({"text": input_preview, "input": input.clone()}),
        );
        self.run_log.flush().await;
        Ok(())
    }

    pub(crate) async fn finish_run(
        &self,
        run_id: Option<&str>,
        result: &crate::Result<AgentRunResult>,
    ) {
        let Some(run_id) = run_id else {
            return;
        };
        match result {
            Ok(result) => {
                let session_status = match result.status {
                    AgentRunStatus::Completed | AgentRunStatus::MaxTurns => {
                        SessionStatus::Completed
                    }
                    AgentRunStatus::StopRequested => SessionStatus::Interrupted,
                };
                let event_type = if result.status == AgentRunStatus::StopRequested {
                    "run_interrupted"
                } else {
                    "run_finished"
                };
                self.run_event(
                    event_type,
                    json!({"status": session_status.as_str(), "agent_status": result.status}),
                );
                self.run_log.end_session(&self.session_id, session_status);
                if let Some(session) = &self.session_index {
                    let _ = session
                        .data_home
                        .update_session_status(&session.session_id, session_status)
                        .await;
                }
                self.run_log.flush().await;
            }
            Err(exc) => {
                self.run_event(
                    "run_error",
                    json!({"status": "error", "message": exc.to_string()}),
                );
                self.run_log
                    .end_session(&self.session_id, SessionStatus::Error);
                if let Some(session) = &self.session_index {
                    let _ = session
                        .data_home
                        .update_session_status(&session.session_id, SessionStatus::Error)
                        .await;
                }
                self.run_log.flush().await;
            }
        }
        self.clear_active_run(run_id);
    }

    fn private_dir_id(&self) -> &str {
        self.session_index
            .as_ref()
            .map(|session| session.private_dir_id.as_str())
            .unwrap_or(&self.session_id)
    }

    fn event(&self, event_type: impl Into<String>, turn: Option<i64>, payload: serde_json::Value) {
        let event_type = event_type.into();
        let state = self
            .state
            .lock()
            .expect("agent log state mutex poisoned")
            .clone();
        let run_id = state.run_id.unwrap_or_else(|| "unknown".to_string());
        self.run_event_with_context(
            run_id,
            event_type,
            turn,
            state.generation_id,
            state.reboot_depth,
            state.phase,
            payload,
        );
    }

    fn run_event_with_context(
        &self,
        run_id: String,
        event_type: impl Into<String>,
        turn: Option<i64>,
        generation_id: i64,
        reboot_depth: i64,
        phase: impl Into<String>,
        payload: serde_json::Value,
    ) {
        self.run_log.event(EventRecord {
            session_id: self.session_id.clone(),
            run_id,
            event_type: event_type.into(),
            turn,
            generation_id,
            reboot_depth,
            phase: normalized_phase(phase.into()),
            payload,
        });
    }

    fn stream_chunk(&self, kind: &str, content: &str) {
        if content.is_empty() {
            return;
        }
        let state = self
            .state
            .lock()
            .expect("agent log state mutex poisoned")
            .clone();
        let Some(run_id) = state.run_id else {
            return;
        };
        self.run_log.stream_chunk(StreamChunkEvent {
            session_id: self.session_id.clone(),
            run_id,
            kind: kind.to_string(),
            content: content.to_string(),
            turn: state.turn,
            generation_id: state.generation_id,
            reboot_depth: state.reboot_depth,
            phase: normalized_phase(state.phase),
        });
    }

    fn update_turn(&self, turn: i64) {
        let mut state = self.state.lock().expect("agent log state mutex poisoned");
        state.turn = Some(turn);
    }

    fn current_turn(&self) -> Option<i64> {
        self.state
            .lock()
            .expect("agent log state mutex poisoned")
            .turn
    }

    fn current_run_id(&self) -> Option<String> {
        self.state
            .lock()
            .expect("agent log state mutex poisoned")
            .run_id
            .clone()
    }
}

fn normalized_phase(phase: String) -> String {
    if phase.trim().is_empty() {
        "main".to_string()
    } else {
        phase
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn logger_without_session_index_records_user_message() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("session.sqlite");
        let run_log = RunLog::init(&db).await.unwrap();
        let logger = AgentLogger::new(
            AgentLogRef {
                id: "child-agent".to_string(),
                session_db_path: db,
                conversation_path: tmp.path().join("conversation.jsonl"),
            },
            run_log.clone(),
            "child-agent",
        );

        logger
            .start_run(
                "run-1",
                &OneOrMany::one(UserContent::text("investigate the workspace")),
            )
            .await
            .unwrap();

        let page = run_log
            .load_chat_timeline_page("child-agent", 1, 10)
            .await
            .unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.items[0].role.as_deref(), Some("user"));
        assert_eq!(page.items[0].content, "investigate the workspace");
    }
}
