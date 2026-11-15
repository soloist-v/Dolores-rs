use crate::agent::{AgentRunError, AgentRunState};
use crate::events::event::{ContextRecoveryEvent, DataChangedEvent, McpStateChangedEvent};
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ServiceNotification {
    DataChanged(DataChangedEvent),
    AgentRunStateChanged {
        session_id: String,
        run_id: String,
        state: AgentRunState,
    },
    AgentRunErr {
        session_id: String,
        error: AgentRunError,
    },
    AgentCompletionError {
        session_id: String,
        retry_count: usize,
        error: AgentRunError,
    },
    McpStateChanged(McpStateChangedEvent),
    AgentContextRecovery(ContextRecoveryEvent),
    SessionCreate,
    AgentStartupStarted(String),
}

pub type ServiceNotificationSender = tokio::sync::broadcast::Sender<ServiceNotification>;
pub type ServiceNotificationReceiver = tokio::sync::broadcast::Receiver<ServiceNotification>;

static SERVICE_NOTIFICATION: LazyLock<(ServiceNotificationSender, ServiceNotificationReceiver)> =
    LazyLock::new(|| tokio::sync::broadcast::channel(512));

pub fn service_notify(event: ServiceNotification) {
    if let Err(e) = SERVICE_NOTIFICATION.0.send(event) {
        crate::error!("failed to send service notification: {e:#}");
    }
}

pub fn subscribe_service_notify() -> ServiceNotificationReceiver {
    SERVICE_NOTIFICATION.0.subscribe()
}

impl ServiceNotification {
    /// Invalidate project metadata and session lists after a structural change.
    pub fn session_list_changed() -> ServiceNotification {
        Self::session_changed("")
    }

    pub fn session_changed(id: &str) -> ServiceNotification {
        ServiceNotification::DataChanged(DataChangedEvent::Session { id: id.to_string() })
    }

    pub fn conversation_committed(
        session_id: &str,
        generation: &str,
        commit_seq: i64,
    ) -> ServiceNotification {
        ServiceNotification::DataChanged(DataChangedEvent::ConversationCommitted {
            session_id: session_id.to_string(),
            generation: generation.to_string(),
            commit_seq,
        })
    }

    pub fn conversation_delta_changed(session_id: &str) -> ServiceNotification {
        ServiceNotification::DataChanged(DataChangedEvent::ConversationDelta {
            session_id: session_id.to_string(),
        })
    }

    pub fn agent_run_err(session_id: &str, error: AgentRunError) -> ServiceNotification {
        ServiceNotification::AgentRunErr {
            session_id: session_id.to_string(),
            error,
        }
    }

    pub fn agent_completion_error(
        session_id: &str,
        retry_count: usize,
        error: String,
    ) -> ServiceNotification {
        ServiceNotification::AgentCompletionError {
            session_id: session_id.to_string(),
            retry_count,
            error: AgentRunError::CompletionError(error),
        }
    }

    pub fn stream_cache_cleaned(session_id: &str) -> ServiceNotification {
        ServiceNotification::DataChanged(DataChangedEvent::StreamCacheCleaned {
            session_id: session_id.to_string(),
        })
    }

    pub fn agent_run_state(
        session_id: &str,
        run_id: &str,
        state: AgentRunState,
    ) -> ServiceNotification {
        ServiceNotification::AgentRunStateChanged {
            session_id: session_id.to_string(),
            run_id: run_id.to_string(),
            state,
        }
    }

    pub fn mcp_state_changed(state: McpStateChangedEvent) -> ServiceNotification {
        ServiceNotification::McpStateChanged(state)
    }

    pub fn agent_context_recovery(evt: ContextRecoveryEvent) -> ServiceNotification {
        ServiceNotification::AgentContextRecovery(evt)
    }

    pub fn tool_directory_changed(server_id: &str, generation: i64) -> ServiceNotification {
        ServiceNotification::DataChanged(DataChangedEvent::ToolDirectory {
            server_id: server_id.to_string(),
            generation,
        })
    }

    pub fn agent_input_request_changed(session_id: &str, request_id: &str) -> ServiceNotification {
        ServiceNotification::DataChanged(DataChangedEvent::AgentInputRequest {
            session_id: session_id.to_string(),
            request_id: request_id.to_string(),
        })
    }

    pub fn agent_plan_changed(session_id: &str, run_id: &str, version: i64) -> ServiceNotification {
        ServiceNotification::DataChanged(DataChangedEvent::AgentPlan {
            session_id: session_id.to_string(),
            run_id: run_id.to_string(),
            version,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completion_error_notification_contains_retry_and_typed_error() {
        let notification =
            ServiceNotification::agent_completion_error("session-1", 2, "request failed".into());

        match notification {
            ServiceNotification::AgentCompletionError {
                session_id,
                retry_count,
                error: AgentRunError::CompletionError(error),
            } => {
                assert_eq!(session_id, "session-1");
                assert_eq!(retry_count, 2);
                assert_eq!(error, "request failed");
            }
            other => panic!("unexpected notification: {other:?}"),
        }
    }

    #[test]
    fn agent_plan_notification_contains_run_and_version() {
        let notification = ServiceNotification::agent_plan_changed("session-1", "run-2", 7);
        match notification {
            ServiceNotification::DataChanged(DataChangedEvent::AgentPlan {
                session_id,
                run_id,
                version,
            }) => {
                assert_eq!(session_id, "session-1");
                assert_eq!(run_id, "run-2");
                assert_eq!(version, 7);
            }
            other => panic!("unexpected notification: {other:?}"),
        }
    }
}
