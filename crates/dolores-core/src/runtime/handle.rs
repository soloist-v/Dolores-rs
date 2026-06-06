use super::types::RuntimeCommand;
use super::{RunId, RuntimeHandle, RuntimeLifecycle, RuntimeNotification, actor::new_run_id};
use crate::agent::AgentRunResult;
use crate::storage::{ChatItemRecord, SessionSummary, StreamChunkRecord, ToolCallRecord};
use anyhow::{Result, anyhow};
use rig_core::{OneOrMany, message::UserContent};
use tokio::sync::{broadcast, oneshot};

impl PartialEq for RuntimeHandle {
    fn eq(&self, other: &Self) -> bool {
        self.session_id == other.session_id && self.data_home == other.data_home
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
        if session_id == self.session_id {
            self.run_log.flush().await;
            return self
                .run_log
                .load_chat_timeline(session_id, after_seq, limit)
                .await;
        }
        self.data_home
            .load_chat_timeline(session_id, after_seq, limit)
            .await
    }

    pub async fn load_chat_timeline_before(
        &self,
        session_id: &str,
        before_seq: i64,
        limit: i64,
    ) -> Result<Vec<ChatItemRecord>> {
        if session_id == self.session_id {
            self.run_log.flush().await;
            return self
                .run_log
                .load_chat_timeline_before(session_id, before_seq, limit)
                .await;
        }
        self.data_home
            .load_chat_timeline_before(session_id, before_seq, limit)
            .await
    }

    pub async fn load_tool_call(&self, tool_call_id: i64) -> Result<Option<ToolCallRecord>> {
        self.run_log.flush().await;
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

    pub async fn reset_from_user_chat_item(&self, item_id: i64) -> Result<Option<String>> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(RuntimeCommand::ResetFromUserChatItem {
                item_id,
                reply: reply_tx,
            })
            .await
            .map_err(|_| anyhow!("AgentRuntime is stopped"))?;
        reply_rx
            .await
            .map_err(|_| anyhow!("AgentRuntime dropped reset response"))?
    }

    pub async fn send_input(
        &self,
        input: OneOrMany<UserContent>,
        max_turns: usize,
    ) -> Result<RunId> {
        self.state.begin_run()?;
        let run_id = new_run_id();
        let (started_tx, started_rx) = oneshot::channel();
        if self
            .tx
            .send(RuntimeCommand::SendInput {
                run_id: run_id.clone(),
                input,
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
        input: OneOrMany<UserContent>,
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
                input,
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

    pub(super) async fn shutdown(&self) -> Result<()> {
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
