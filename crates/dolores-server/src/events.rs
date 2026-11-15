//! Broadcast invalidations. Actual runtime state is retrieved over HTTP.
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tokio::sync::broadcast;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Invalidation {
    pub r#type: &'static str,
    pub seq: u64,
    pub topic: String,
    pub key: String,
    pub session_id: Option<String>,
    /// Only identifiers and entity categories; no message/error/state content.
    pub metadata: Option<Value>,
}
#[derive(Default)]
struct EventState {
    seq: u64,
    states: BTreeMap<(String, String), (u64, Value)>,
}
#[derive(Clone)]
pub struct EventHub {
    pub epoch: String,
    sender: broadcast::Sender<Invalidation>,
    state: Arc<Mutex<EventState>>,
}
impl Default for EventHub {
    fn default() -> Self {
        Self {
            epoch: Uuid::now_v7().to_string(),
            sender: broadcast::channel(512).0,
            state: Arc::new(Mutex::new(EventState::default())),
        }
    }
}
impl EventHub {
    pub fn subscribe(&self) -> broadcast::Receiver<Invalidation> {
        self.sender.subscribe()
    }
    pub fn ready(&self) -> Value {
        json!({"type":"ready", "epoch":self.epoch, "seq":self.state.lock().unwrap().seq})
    }
    pub fn emit(&self, topic: &str, payload: Value) -> Result<(), String> {
        let session_id = payload
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let key = format!(
            "{}:{}",
            session_id.as_deref().unwrap_or("global"),
            payload
                .get("serverName")
                .or_else(|| payload.get("requestId"))
                .map(Value::to_string)
                .unwrap_or_default()
        );
        let mut state = self.state.lock().unwrap();
        if topic == "sidecar://agent-run-state" {
            if let Some((_, previous)) = state.states.get(&(topic.to_owned(), key.clone())) {
                let same_run = previous["runId"] == payload["runId"];
                let prior = previous["state"].as_str().unwrap_or("");
                let incoming = payload["state"].as_str().unwrap_or("");
                let prior_terminal = !matches!(prior, "running" | "stopping" | "finalizing");
                let incoming_terminal = !matches!(incoming, "running" | "stopping" | "finalizing");
                if same_run
                    && (prior_terminal
                        || (matches!(prior, "stopping" | "finalizing") && incoming == "running"))
                {
                    return Ok(());
                }
                if !same_run && incoming_terminal && !prior_terminal {
                    return Ok(());
                }
                let previous_id = previous["runId"]
                    .as_str()
                    .and_then(|id| Uuid::parse_str(id).ok());
                let incoming_id = payload["runId"]
                    .as_str()
                    .and_then(|id| Uuid::parse_str(id).ok());
                if let (Some(previous), Some(incoming)) = (previous_id, incoming_id) {
                    if previous.get_version_num() == 7
                        && incoming.get_version_num() == 7
                        && previous > incoming
                    {
                        return Ok(());
                    }
                }
            }
            let session_prefix = format!("{}:", session_id.as_deref().unwrap_or("global"));
            let running = payload["state"] == "running";
            let completed = payload["state"] == "completed";
            state.states.retain(|(topic, key), _| {
                let same_session = key.starts_with(&session_prefix);
                if topic == "sidecar://session-start" && (same_session || key == "global:") {
                    return false;
                }
                if !same_session {
                    return true;
                }
                match topic.as_str() {
                    "sidecar://agent-run-error" => !(running || completed),
                    "sidecar://agent-completion-error" => false,
                    "sidecar://context-recovery" => false,
                    _ => true,
                }
            });
        }
        state.seq += 1;
        // Data invalidations are reconstructible; retain only latest runtime state per resource.
        let metadata = if topic == "sidecar://data-changed" {
            Some(payload.clone())
        } else {
            None
        };
        if metadata.is_none() {
            let seq = state.seq;
            state
                .states
                .insert((topic.to_owned(), key.clone()), (seq, payload));
            // Bound reconnect snapshots even when sessions/install requests accumulate.
            if state.states.len() > 2048 {
                if let Some(oldest) = state
                    .states
                    .iter()
                    .min_by_key(|(_, (seq, _))| seq)
                    .map(|(key, _)| key.clone())
                {
                    state.states.remove(&oldest);
                }
            }
        }
        let event = Invalidation {
            r#type: "changed",
            seq: state.seq,
            topic: topic.to_owned(),
            key,
            session_id,
            metadata,
        };
        let _ = self.sender.send(event);
        Ok(())
    }
    pub fn read_state(&self, parameters: Value) -> Result<Value, String> {
        let topic = parameters
            .get("topic")
            .and_then(Value::as_str)
            .ok_or("topic is required")?;
        let key = parameters
            .get("key")
            .and_then(Value::as_str)
            .ok_or("key is required")?;
        Ok(self
            .state
            .lock()
            .unwrap()
            .states
            .get(&(topic.to_owned(), key.to_owned()))
            .map(|(_, payload)| payload.clone())
            .unwrap_or(Value::Null))
    }
    pub fn read_states(&self) -> Value {
        Value::Array(self.state.lock().unwrap().states.iter().map(|((topic,key),(seq,payload))|
            json!({"topic":topic,"key":key,"seq":seq,"payload":payload})).collect())
    }
    pub fn resync(&self) {
        let _ = self.sender.send(Invalidation {
            r#type: "resync",
            seq: 0,
            topic: String::new(),
            key: String::new(),
            session_id: None,
            metadata: None,
        });
    }
    pub fn reset(&self) {
        self.state.lock().unwrap().states.clear();
        self.resync();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delayed_outbox_events_do_not_reopen_a_stopping_or_finished_run() {
        let hub = EventHub::default();
        let emit = |run: &str, state: &str| {
            hub.emit(
                "sidecar://agent-run-state",
                json!({"sessionId":"session","runId":run,"state":state}),
            )
            .unwrap()
        };
        let read = || {
            hub.read_state(json!({"topic":"sidecar://agent-run-state","key":"session:"}))
                .unwrap()
        };
        emit("run-1", "running");
        emit("run-1", "stopping");
        emit("run-1", "running");
        assert_eq!(read()["state"], "stopping");
        emit("run-1", "interrupted");
        emit("run-1", "running");
        assert_eq!(read()["state"], "interrupted");
        emit("run-2", "running");
        emit("run-1", "completed");
        assert_eq!(read()["runId"], "run-2");
    }
}
