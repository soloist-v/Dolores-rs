use super::*;

pub fn emit_service_notification(app: &EventHub, notification: ServiceNotification) {
    match notification {
        ServiceNotification::DataChanged(event) => emit_data_changed(app, event),
        ServiceNotification::AgentRunStateChanged {
            session_id,
            run_id,
            state,
        } => {
            let state = match state {
                AgentRunState::Running => "running",
                AgentRunState::Stopping => "stopping",
                AgentRunState::Finalizing => "finalizing",
                AgentRunState::Interrupted => "interrupted",
                AgentRunState::Limited => "limited",
                AgentRunState::Completed => "completed",
                AgentRunState::Failed => "failed",
            };
            let payload = serde_json::json!({
                "sessionId": session_id,
                "runId": run_id,
                "state": state,
            });
            if let Err(error) = app.emit(AGENT_RUN_STATE_EVENT, payload) {
                eprintln!("[bridge] failed to emit agent run state: {error}");
            }
        }
        ServiceNotification::AgentRunErr { session_id, error } => {
            let payload = serde_json::json!({
                "sessionId": session_id,
                "error": agent_run_error_payload(error),
            });
            if let Err(error) = app.emit(AGENT_RUN_ERROR_EVENT, payload) {
                eprintln!("[bridge] failed to emit agent run error: {error}");
            }
        }
        ServiceNotification::AgentCompletionError {
            session_id,
            retry_count,
            error,
        } => {
            let payload = serde_json::json!({
                "sessionId": session_id,
                "retryCount": retry_count,
                "error": agent_run_error_payload(error),
            });
            if let Err(error) = app.emit(AGENT_COMPLETION_ERROR_EVENT, payload) {
                eprintln!("[bridge] failed to emit agent completion error: {error}");
            }
        }
        ServiceNotification::McpStateChanged(event) => {
            let (session_id, name, state, error) = match event {
                McpStateChangedEvent::Connecting { session_id, name } => {
                    (session_id, name, "connecting", None)
                }
                McpStateChangedEvent::Connected { session_id, name } => {
                    (session_id, name, "connected", None)
                }
                McpStateChangedEvent::ConnectError {
                    session_id,
                    name,
                    error,
                } => (session_id, name, "error", Some(error)),
                McpStateChangedEvent::FetchingTools { session_id, name } => {
                    (session_id, name, "fetching_tools", None)
                }
                McpStateChangedEvent::FetchToolsError {
                    session_id,
                    name,
                    error,
                } => (session_id, name, "error", Some(error)),
                McpStateChangedEvent::FetchedTools { session_id, name } => {
                    (session_id, name, "fetched_tools", None)
                }
            };
            let payload = serde_json::json!({
                "sessionId": session_id,
                "serverName": name,
                "state": state,
                "error": error,
            });
            if let Err(error) = app.emit(MCP_STATE_EVENT, payload) {
                eprintln!("[bridge] failed to emit MCP state: {error}");
            }
        }
        ServiceNotification::SessionCreate => emit_session_start(app, None),
        ServiceNotification::AgentStartupStarted(session_id) => {
            emit_session_start(app, Some(session_id))
        }
        ServiceNotification::AgentContextRecovery(event) => {
            let (session_id, state, message) = match event {
                ContextRecoveryEvent::Start { session_id } => (session_id, "start", None),
                ContextRecoveryEvent::Progress {
                    session_id,
                    message,
                } => (session_id, "progress", Some(message)),
                ContextRecoveryEvent::End { session_id } => (session_id, "end", None),
            };
            let payload = serde_json::json!({
                "sessionId": session_id,
                "state": state,
                "message": message,
            });
            if let Err(error) = app.emit(CONTEXT_RECOVERY_EVENT, payload) {
                eprintln!("[bridge] failed to emit context recovery state: {error}");
            }
        }
    }
}

pub(super) fn emit_session_start(app: &EventHub, session_id: Option<String>) {
    let payload = serde_json::json!({
        "sessionId": session_id,
    });
    if let Err(error) = app.emit(SESSION_START_EVENT, payload) {
        eprintln!("[bridge] failed to emit session start: {error}");
    }
}

pub(super) fn agent_run_error_payload(error: AgentRunError) -> Value {
    let message = error.to_string();
    match error {
        AgentRunError::ContextLimitExceeded {
            estimated_tokens,
            limit_tokens,
            origin,
            detail,
        } => serde_json::json!({
            "type": "contextLimitExceeded",
            "message": message,
            "estimatedTokens": estimated_tokens,
            "limitTokens": limit_tokens,
            "origin": origin,
            "detail": detail,
        }),
        AgentRunError::StreamCancel => serde_json::json!({
            "type": "streamCancel",
            "message": message,
        }),
        AgentRunError::MaxTurnsIllegal => serde_json::json!({
            "type": "maxTurnsIllegal",
            "message": message,
        }),
        AgentRunError::LogMessageError(_) => serde_json::json!({
            "type": "logMessageError",
            "message": message,
        }),
        AgentRunError::AddUserMessageError(_) => serde_json::json!({
            "type": "addUserMessageError",
            "message": message,
        }),
        AgentRunError::AddSyntheticUserMessageError(_) => serde_json::json!({
            "type": "addSyntheticUserMessageError",
            "message": message,
        }),
        AgentRunError::PrepareError(_) => serde_json::json!({
            "type": "prepareError",
            "message": message,
        }),
        AgentRunError::UpdateLastExtDataError(_) => serde_json::json!({
            "type": "updateLastExtDataError",
            "message": message,
        }),
        AgentRunError::UpdateSessionUsageError(_) => serde_json::json!({
            "type": "updateSessionUsageError",
            "message": message,
        }),
        AgentRunError::PartialCompletionError(_)
        | AgentRunError::ProtocolError(_)
        | AgentRunError::CompletionError(_) => serde_json::json!({
            "type": "completionError",
            "message": message,
        }),
    }
}

pub(super) fn emit_data_changed(app: &EventHub, event: DataChangedEvent) {
    if let Err(error) = app.emit(DATA_CHANGED_EVENT, data_changed_payload(event)) {
        eprintln!("[bridge] emit failed: {error}");
    }
}

pub(super) fn data_changed_payload(event: DataChangedEvent) -> Value {
    // Translate core's tagged `DataChangedEvent` into the flat shape
    // the renderer expects: the JS layer keys off `entityKind` and
    // `entityId` rather than the Rust-side variants.
    let (entity_kind, entity_id, session_id, run_id) = match event {
        DataChangedEvent::Settings => (DataEntityKind::Settings, None, None, None),
        DataChangedEvent::FileChanges { session_id, run_id } => (
            DataEntityKind::FileChanges,
            None,
            Some(session_id),
            Some(run_id),
        ),
        DataChangedEvent::AgentDirectory { scope_id } => {
            (DataEntityKind::AgentDirectory, Some(scope_id), None, None)
        }
        DataChangedEvent::AgentActivity { session_id } => {
            (DataEntityKind::AgentActivity, None, Some(session_id), None)
        }
        DataChangedEvent::ConversationCommitted {
            session_id,
            generation,
            commit_seq,
        } => {
            return serde_json::json!({"entityKind":DataEntityKind::Timeline,"entityId":null,"sessionId":session_id,"runId":null,"source":{"generation":generation,"commitSeq":commit_seq}});
        }
        DataChangedEvent::Browser { root_session_id } => {
            (DataEntityKind::Browser, None, Some(root_session_id), None)
        }
        DataChangedEvent::ConversationDelta { session_id } => {
            (DataEntityKind::StreamChunk, None, Some(session_id), None)
        }
        DataChangedEvent::StreamCacheCleaned { session_id } => {
            (DataEntityKind::StreamChunk, None, Some(session_id), None)
        }
        DataChangedEvent::Session { id } => {
            if id.is_empty() {
                (DataEntityKind::SessionList, None, None, None)
            } else {
                (DataEntityKind::Session, Some(id.clone()), Some(id), None)
            }
        }
        DataChangedEvent::AgentInputRequest {
            session_id,
            request_id,
        } => (
            DataEntityKind::AgentInput,
            Some(request_id),
            Some(session_id),
            None,
        ),
        DataChangedEvent::AgentPlan {
            session_id,
            run_id,
            version,
        } => (
            DataEntityKind::AgentPlan,
            Some(version.to_string()),
            Some(session_id),
            Some(run_id),
        ),
        DataChangedEvent::ToolRuntime {
            runtime_id,
            scope_id,
            revision,
        } => (
            DataEntityKind::ToolRuntime,
            Some(format!("{runtime_id}:{revision}")),
            scope_id,
            None,
        ),
        DataChangedEvent::ToolInvocation {
            session_id,
            run_id,
            invocation_id,
        } => (
            DataEntityKind::ToolInvocation,
            Some(invocation_id),
            Some(session_id),
            Some(run_id),
        ),
        DataChangedEvent::Installation { id } => (DataEntityKind::Installation, id, None, None),
        DataChangedEvent::ToolDirectory {
            server_id,
            generation,
        } => (
            DataEntityKind::ToolDirectory,
            Some(format!("{server_id}:{generation}")),
            None,
            None,
        ),
    };
    serde_json::json!({
        "entityKind": entity_kind,
        "entityId": entity_id,
        "sessionId": session_id,
        "runId": run_id,
        "seq": entity_id.as_ref().and_then(|value| value.parse::<i64>().ok()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_change_notifications_only_identify_committed_data() {
        let payload = data_changed_payload(DataChangedEvent::FileChanges {
            session_id: "root".into(),
            run_id: "task".into(),
        });
        assert_eq!(payload["entityKind"], "file_changes");
        assert_eq!(payload["sessionId"], "root");
        assert_eq!(payload["runId"], "task");
        assert!(payload.get("files").is_none() && payload.get("patch").is_none());
    }

    #[test]
    fn conversation_commit_invalidates_the_session_without_a_fabricated_message_id() {
        let payload = data_changed_payload(DataChangedEvent::ConversationCommitted {
            session_id: "session-a".into(),
            generation: "store-a".into(),
            commit_seq: 265,
        });
        assert_eq!(payload["entityKind"], "timeline");
        assert_eq!(payload["sessionId"], "session-a");
        assert!(payload["entityId"].is_null());
        assert_eq!(
            payload["source"],
            serde_json::json!({
                "generation": "store-a", "commitSeq": 265,
            })
        );
    }
}
