use super::*;

pub(super) fn emit_node_install_progress(app: &EventHub, request_id: u64, event: NodeInstallEvent) {
    tracing::info!(
        request_id,
        stage = ?event.stage,
        downloaded_bytes = ?event.downloaded_bytes,
        total_bytes = ?event.total_bytes,
        "Node.js installation: {}",
        event.message
    );
    let payload = serde_json::json!({
        "requestId": request_id,
        "stage": event.stage,
        "message": event.message,
        "downloadedBytes": event.downloaded_bytes,
        "totalBytes": event.total_bytes,
    });
    if let Err(error) = app.emit(NODE_INSTALL_PROGRESS_EVENT, payload) {
        tracing::warn!("failed to emit Node.js installation progress: {error}");
    }
}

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
        DataChangedEvent::Conversation { id, session_id } => (
            DataEntityKind::Timeline,
            Some(id.to_string()),
            Some(session_id),
            None,
        ),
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
        DataChangedEvent::NodeEnvironments => (DataEntityKind::NodeEnvironments, None, None, None),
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
