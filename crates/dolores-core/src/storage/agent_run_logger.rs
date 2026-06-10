use super::run_log::{EventRecord, RunLog, StreamChunkEvent};
use serde_json::Value;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone)]
pub struct RunLogNotification {
    pub session_id: String,
    pub event_type: String,
    pub entity_kind: Option<String>,
    pub entity_id: Option<String>,
}

pub type RunLogNotifier = Arc<dyn Fn(RunLogNotification) + Send + Sync>;

#[derive(Debug, Clone, Default)]
struct AgentRunLogState {
    run_id: Option<String>,
    turn: Option<i64>,
    generation_id: i64,
    reboot_depth: i64,
    phase: String,
}

#[derive(Clone)]
pub struct AgentRunLogger {
    run_log: RunLog,
    session_id: String,
    state: Arc<Mutex<AgentRunLogState>>,
    notifier: Option<RunLogNotifier>,
}

impl AgentRunLogger {
    pub fn new(
        run_log: RunLog,
        session_id: impl Into<String>,
        notifier: Option<RunLogNotifier>,
    ) -> Self {
        Self {
            run_log,
            session_id: session_id.into(),
            state: Arc::new(Mutex::new(AgentRunLogState {
                phase: "main".to_string(),
                ..Default::default()
            })),
            notifier,
        }
    }

    pub fn set_active_run(
        &self,
        run_id: impl Into<String>,
        generation_id: i64,
        reboot_depth: i64,
        phase: impl Into<String>,
    ) {
        let mut state = self
            .state
            .lock()
            .expect("agent run log state mutex poisoned");
        state.run_id = Some(run_id.into());
        state.turn = None;
        state.generation_id = generation_id;
        state.reboot_depth = reboot_depth;
        state.phase = normalized_phase(phase.into());
    }

    pub fn clear_active_run(&self, run_id: &str) {
        let mut state = self
            .state
            .lock()
            .expect("agent run log state mutex poisoned");
        if state.run_id.as_deref() == Some(run_id) {
            *state = AgentRunLogState {
                phase: "main".to_string(),
                ..Default::default()
            };
        }
    }

    pub fn active_run_id(&self) -> Option<String> {
        self.current_run_id()
    }

    pub fn user_message(
        &self,
        run_id: impl Into<String>,
        generation_id: i64,
        reboot_depth: i64,
        payload: Value,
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

    pub fn turn_start(&self, turn: i64) {
        self.update_turn(turn);
        self.event("turn_start", Some(turn), serde_json::json!({"turn": turn}));
    }

    pub fn model_call(&self, turn: i64, payload: Value) {
        self.update_turn(turn);
        self.event("model_call", Some(turn), payload);
    }

    pub fn model_response(&self, turn: i64, payload: Value) {
        self.event("model_response", Some(turn), payload);
    }

    pub fn turn_end(&self, turn: i64, payload: Value) {
        self.event("turn_end", Some(turn), payload);
    }

    pub fn tool_start(&self, turn: Option<i64>, payload: Value) {
        self.event("tool_start", turn.or_else(|| self.current_turn()), payload);
    }

    pub fn tool_result(&self, turn: Option<i64>, payload: Value) {
        self.event("tool_result", turn.or_else(|| self.current_turn()), payload);
    }

    pub fn run_event(&self, event_type: impl Into<String>, payload: Value) {
        self.event(event_type, None, payload);
    }

    pub async fn update_tool_call_metadata(
        &self,
        tool_call_id: impl Into<String>,
        tool_name: impl Into<String>,
        metadata: Value,
    ) -> crate::Result<()> {
        let tool_call_id = tool_call_id.into();
        self.run_log
            .update_tool_call_metadata(
                self.session_id.clone(),
                tool_call_id.clone(),
                tool_name.into(),
                metadata,
            )
            .await?;
        self.notify(
            "tool_call_metadata".to_string(),
            Some("tool_call".to_string()),
            Some(tool_call_id),
        );
        Ok(())
    }

    pub fn context_rebuild_start(&self, generation_id: i64, reboot_depth: i64, reason: &str) {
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
            serde_json::json!({
                "phase": "rebuild",
                "generation_id": generation_id,
                "reboot_depth": reboot_depth,
                "reason": reason,
            }),
        );
    }

    pub fn assistant_delta(&self, content: &str) {
        self.stream_chunk("assistant", content);
    }

    pub fn reasoning_delta(&self, content: &str) {
        self.stream_chunk("reasoning", content);
    }

    fn event(&self, event_type: impl Into<String>, turn: Option<i64>, payload: Value) {
        let event_type = event_type.into();
        let state = self
            .state
            .lock()
            .expect("agent run log state mutex poisoned")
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
        payload: Value,
    ) {
        let event_type = event_type.into();
        self.run_log.event(EventRecord {
            session_id: self.session_id.clone(),
            run_id,
            event_type: event_type.clone(),
            turn,
            generation_id,
            reboot_depth,
            phase: normalized_phase(phase.into()),
            payload,
        });
        self.notify(event_type, None, None);
    }

    fn stream_chunk(&self, kind: &str, content: &str) {
        if content.is_empty() {
            return;
        }
        let state = self
            .state
            .lock()
            .expect("agent run log state mutex poisoned")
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
        self.notify(kind.to_string(), Some(kind.to_string()), None);
    }

    fn update_turn(&self, turn: i64) {
        let mut state = self
            .state
            .lock()
            .expect("agent run log state mutex poisoned");
        state.turn = Some(turn);
    }

    fn current_turn(&self) -> Option<i64> {
        self.state
            .lock()
            .expect("agent run log state mutex poisoned")
            .turn
    }

    fn current_run_id(&self) -> Option<String> {
        self.state
            .lock()
            .expect("agent run log state mutex poisoned")
            .run_id
            .clone()
    }

    fn notify(&self, event_type: String, entity_kind: Option<String>, entity_id: Option<String>) {
        if let Some(notifier) = &self.notifier {
            notifier(RunLogNotification {
                session_id: self.session_id.clone(),
                event_type,
                entity_kind,
                entity_id,
            });
        }
    }
}

fn normalized_phase(phase: String) -> String {
    if phase.trim().is_empty() {
        "main".to_string()
    } else {
        phase
    }
}
