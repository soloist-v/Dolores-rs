use super::bootstrap;
use super::types::{ActiveRun, RuntimeCommand};
use super::{RunId, RunStatus, RuntimeInner, RuntimeLifecycle, RuntimeNotification, RuntimeState};
use crate::agent::{AgentRunResult, AgentRunStatus};
use crate::input::{
    externalize_large_user_input, materialize_user_content, summarize_user_content,
};
use crate::storage::{RunLogNotification, RunLogNotifier, SessionStatus};
use anyhow::{Result, anyhow};
use rig_core::{OneOrMany, message::UserContent};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::{broadcast, mpsc, oneshot};

pub(crate) async fn runtime_actor(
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
                match start_run(
                    &inner,
                    tx.clone(),
                    notifications.clone(),
                    run_id,
                    input,
                    max_turns,
                    started,
                    finished,
                )
                .await
                {
                    Ok(run) => active = Some(run),
                    Err(()) => state.finish_run(),
                }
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
                    && let Err(exc) = bootstrap::apply_model_selection(&inner, &model_id).await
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
                    inner.agent_logger.run_event(
                        "stop_requested",
                        json!({"run_id": run.run_id, "reason": "user_interrupt"}),
                    );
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
                        let result = bootstrap::apply_model_selection(&inner, &model_id).await;
                        let _ = reply.send(result);
                    }
                    Err(exc) => {
                        let _ = reply.send(Err(exc));
                    }
                }
            }
            RuntimeCommand::ResetFromUserChatItem { item_id, reply } => {
                if active.is_some() {
                    let _ = reply.send(Err(anyhow!(
                        "AgentRuntime is running; stop the current run before resetting history"
                    )));
                    continue;
                }
                let result = reset_from_user_chat_item(&inner, &notifications, item_id).await;
                let _ = reply.send(result);
            }
            RuntimeCommand::Shutdown { reply } => {
                if let Some(run) = active.take() {
                    run.join.abort();
                    let _ = run.join.await;
                    interrupt_run(
                        &inner,
                        &notifications,
                        &state,
                        run.run_id,
                        SessionStatus::Shutdown,
                    )
                    .await;
                }
                inner.agent_manager.stop_all().await;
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
            SessionStatus::RuntimeStopped,
        )
        .await;
    }
    inner.agent_manager.stop_all().await;
    inner.pfs_runtime.shutdown_graceful().await;
    drop(stop_guard);
}

#[allow(clippy::too_many_arguments)]
async fn start_run(
    inner: &RuntimeInner,
    tx: mpsc::Sender<RuntimeCommand>,
    notifications: broadcast::Sender<RuntimeNotification>,
    run_id: RunId,
    input: OneOrMany<UserContent>,
    max_turns: usize,
    started: oneshot::Sender<Result<RunId>>,
    finished: Option<oneshot::Sender<Result<AgentRunResult>>>,
) -> std::result::Result<ActiveRun, ()> {
    let generation_id = 0;
    let materialized_input =
        match materialize_user_content(input, &inner.private_dir, &run_id).await {
            Ok(input) => input,
            Err(exc) => {
                let _ = started.send(Err(exc));
                return Err(());
            }
        };
    let prepared_input =
        match externalize_large_user_input(materialized_input, &inner.session_dir).await {
            Ok(input) => input,
            Err(exc) => {
                let _ = started.send(Err(exc));
                return Err(());
            }
        };
    let input_preview = summarize_user_content(&prepared_input);
    if let Err(exc) = inner
        .data_home
        .update_session_run_started(
            &inner.session_id,
            &input_preview,
            inner.factory.private_dir_id(),
            generation_id,
        )
        .await
    {
        let _ = started.send(Err(exc));
        return Err(());
    }
    inner.run_log.start_session(
        &inner.session_id,
        &input_preview,
        inner.factory.private_dir_id(),
        generation_id,
    );
    inner
        .agent_logger
        .set_active_run(run_id.clone(), generation_id, 0, "main");
    inner.agent_logger.user_message(
        run_id.clone(),
        generation_id,
        0,
        json!({"text": input_preview, "input": prepared_input.clone()}),
    );
    inner.run_log.flush().await;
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
    let join = tokio::spawn(async move {
        let result = agent
            .lock()
            .await
            .run_with_stop(prepared_input, max_turns, Some(task_stop_requested), false)
            .await;
        let _ = tx
            .send(RuntimeCommand::RunFinished {
                run_id: task_run_id,
                result,
                finished,
            })
            .await;
    });

    Ok(ActiveRun {
        run_id,
        join,
        stop_requested,
    })
}

async fn reset_from_user_chat_item(
    inner: &RuntimeInner,
    notifications: &broadcast::Sender<RuntimeNotification>,
    item_id: i64,
) -> Result<Option<String>> {
    inner.run_log.flush().await;
    let Some(reset) = inner
        .run_log
        .reset_from_user_chat_item(&inner.session_id, item_id)
        .await?
    else {
        return Ok(None);
    };
    let input_text = inner
        .factory
        .config()
        .session_store
        .reset_from_user_message_index(reset.user_message_index)
        .await?
        .filter(|text| !text.trim().is_empty())
        .unwrap_or(reset.input_text);
    inner
        .data_home
        .update_session_preview(&inner.session_id, &reset.previous_preview)
        .await?;
    inner
        .data_home
        .update_session_status(&inner.session_id, SessionStatus::Ready)
        .await?;
    inner.agent.lock().await.reload_context_from_store().await?;
    notify_data_changed(
        notifications,
        &inner.session_id,
        Some("reset"),
        Some(item_id.to_string()),
        None,
    );
    Ok(Some(input_text))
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
            let (session_status, notification_status) = match result.status {
                AgentRunStatus::Completed | AgentRunStatus::MaxTurns => {
                    (SessionStatus::Completed, RunStatus::Completed)
                }
                AgentRunStatus::StopRequested => {
                    (SessionStatus::Interrupted, RunStatus::Interrupted)
                }
            };
            let status_text = session_status.as_str();
            let event_type = if result.status == AgentRunStatus::StopRequested {
                "run_interrupted"
            } else {
                "run_finished"
            };
            inner.agent_logger.run_event(
                event_type,
                json!({"status": status_text, "agent_status": result.status}),
            );
            inner.run_log.end_session(&inner.session_id, session_status);
            let _ = inner
                .data_home
                .update_session_status(&inner.session_id, session_status)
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
            inner.agent_logger.clear_active_run(&run_id);
            state.finish_run();
        }
        Err(exc) => {
            inner.agent_logger.run_event(
                "run_error",
                json!({"status": "error", "message": exc.to_string()}),
            );
            inner
                .run_log
                .end_session(&inner.session_id, SessionStatus::Error);
            let _ = inner
                .data_home
                .update_session_status(&inner.session_id, SessionStatus::Error)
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
            inner.agent_logger.clear_active_run(&run_id);
            state.finish_run();
        }
    }
}

async fn interrupt_run(
    inner: &RuntimeInner,
    notifications: &broadcast::Sender<RuntimeNotification>,
    state: &RuntimeState,
    run_id: RunId,
    status: SessionStatus,
) {
    let status_text = status.as_str();
    inner
        .agent_logger
        .run_event("run_interrupted", json!({"status": status_text}));
    inner.run_log.end_session(&inner.session_id, status);
    let _ = inner
        .data_home
        .update_session_status(&inner.session_id, status)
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
    inner.agent_logger.clear_active_run(&run_id);
    state.finish_run();
}

pub(super) fn run_log_notifier(
    notifications: broadcast::Sender<RuntimeNotification>,
) -> RunLogNotifier {
    Arc::new(move |event: RunLogNotification| {
        let _ = notifications.send(RuntimeNotification::AgentEvent {
            session_id: event.session_id.clone(),
            event_type: event.event_type.clone(),
        });
        notify_data_changed(
            &notifications,
            &event.session_id,
            event
                .entity_kind
                .as_deref()
                .or(Some(event.event_type.as_str())),
            event.entity_id,
            None,
        );
    })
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
