//! Product assembly for the generic agent kernel. The execution loop lives in
//! dolores-core; this facade only assembles host ports and maps product results.
use super::{error::AgentRunError, journal::SqliteAgentJournal, model_port::AgentModelPort};
use crate::{
    model::{ModelProfile, RigCompletionModel},
    storage::{PrivateDir, SessionStore},
    tools::{Scope, ToolRuntimeOwner},
};
use dolores_core::agent::{AgentRuntime, EndIntent, RootBindings};
#[cfg(test)]
use dolores_core::agent::{InputSubmission, RunLimits, StopReason};
#[cfg(test)]
use rig_core::message::Message;
#[cfg(test)]
use rig_core::message::UserContent;
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc};
#[cfg(test)]
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentRunResult {
    #[serde(default)]
    pub status: AgentRunStatus,
    pub final_answer: String,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRunStatus {
    #[default]
    Completed,
    Interrupted,
    MaxTurns,
    BudgetExhausted,
}

pub struct ExecutionAgentServices {
    pub runtime: AgentRuntime,
    pub scope: Arc<Scope>,
    pub owner: Option<ToolRuntimeOwner>,
    pub private_dir: PrivateDir,
    pub session: SessionStore,
    pub workspace_root: PathBuf,
    pub model_profile: ModelProfile,
    pub usage_projection: Option<sqlx::SqlitePool>,
    pub initial_history: Vec<dolores_core::agent::RecordedMessage>,
}

pub struct ExecutionAgent {
    id: String,
    pub(super) port: Arc<AgentModelPort>,
    session: SessionStore,
    usage_projection: Option<sqlx::SqlitePool>,
    tools: std::sync::Mutex<Option<Box<dyn dolores_core::agent::ports::ToolScope>>>,
    pub(super) initial_context: Vec<dolores_core::agent::RecordedMessage>,
    kernel: AgentRuntime,
    runtime: std::sync::OnceLock<
        tokio::sync::watch::Receiver<
            Option<Result<dolores_core::agent::AgentHandle, AgentRunError>>,
        >,
    >,
}
struct HostTools {
    scope: Arc<Scope>,
    owner: Option<ToolRuntimeOwner>,
}
#[async_trait::async_trait]
impl dolores_core::agent::ports::ToolScope for HostTools {
    fn domain_identity(&self) -> dolores_core::agent::ToolDomainIdentity {
        self.scope.domain.identity.clone()
    }
    fn shutdown_signal(&self) -> tokio_util::sync::CancellationToken {
        if self.owner.is_some() {
            self.scope.domain.cancellation.clone()
        } else {
            self.scope.lifetime_token()
        }
    }
    async fn shutdown(
        &self,
        deadline: tokio::time::Instant,
    ) -> dolores_core::agent::ShutdownReport {
        self.scope.cancel();
        match &self.owner {
            Some(owner) => {
                let report = owner.shutdown(deadline).await;
                dolores_core::agent::ShutdownReport {
                    complete: report.complete,
                    errors: report.errors,
                    pending_runs: vec![],
                    pending_agents: if report.complete {
                        vec![]
                    } else {
                        vec![self.scope.id.clone()]
                    },
                }
            }
            None => dolores_core::agent::ShutdownReport {
                complete: true,
                ..Default::default()
            },
        }
    }
}
impl ExecutionAgent {
    pub fn new(
        id: String,
        instructions: String,
        model: RigCompletionModel,
        services: ExecutionAgentServices,
    ) -> Self {
        let initial_context =
            std::iter::once(dolores_core::agent::RecordedMessage::from(
                rig_core::message::Message::system(instructions),
            ))
            .chain(services.initial_history.into_iter().filter(|record| {
                !matches!(record.message, rig_core::message::Message::System { .. })
            }))
            .collect();
        Self {
            id: id.clone(),
            initial_context,
            session: services.session.clone(),
            usage_projection: services.usage_projection.clone(),
            kernel: services.runtime,
            runtime: std::sync::OnceLock::new(),
            tools: std::sync::Mutex::new(Some(Box::new(HostTools {
                scope: services.scope.clone(),
                owner: services.owner,
            }))),
            port: Arc::new(AgentModelPort {
                configuration: services
                    .usage_projection
                    .map(|global| (global, services.session.conversation_pool().clone())),
                id,
                model: parking_lot::Mutex::new((model, services.model_profile)),
                scope: services.scope,
                private_dir: services.private_dir,
                workspace_root: services.workspace_root,
                recovery: parking_lot::Mutex::new(None),
            }),
        }
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn scope(&self) -> &Arc<Scope> {
        &self.port.scope
    }
    pub(super) fn set_recovery(&self, recovery: Option<super::recovery::AgentRecovery>) {
        *self.port.recovery.lock() = recovery.map(Arc::new);
    }
    pub fn set_model(&self, model: RigCompletionModel, profile: ModelProfile) {
        *self.port.model.lock() = (model, profile);
    }
    pub(crate) fn take_bindings(&self) -> RootBindings {
        RootBindings {
            model: self.port.clone(),
            input: Arc::new(super::AgentInputPreparer::new(
                self.session.private_dir().clone(),
                self.session.root(),
            )),
            tools: self
                .tools
                .lock()
                .unwrap()
                .take()
                .expect("actor tools transfer only once"),
            journal: SqliteAgentJournal::new(self.session.clone(), self.usage_projection.clone()),
            initial_context: self.initial_context.clone(),
            policy: Arc::new(super::reply_policy::ReplyPolicy::Visible),
            cooperation: Default::default(),
        }
    }
    pub(crate) fn bind_opened(
        &self,
        handle: dolores_core::agent::AgentHandle,
    ) -> anyhow::Result<()> {
        self.runtime
            .set(tokio::sync::watch::channel(Some(Ok(handle))).1)
            .map_err(|_| anyhow::anyhow!("actor already opened"))
    }
    pub async fn runtime(&self) -> Result<dolores_core::agent::AgentHandle, AgentRunError> {
        let mut opened = self
            .runtime
            .get_or_init(|| {
                let bindings = self.take_bindings();
                let kernel = self.kernel.clone();
                let id = self.id.clone();
                let (completed, opened) = tokio::sync::watch::channel(None);
                // Initializing the unique root is owned work, not the lifetime of
                // whichever HTTP caller happens to ask for the first handle.
                tokio::spawn(async move {
                    let result = kernel
                        .open_root(id, bindings)
                        .await
                        .map_err(|error| AgentRunError::PrepareError(error.to_string()));
                    completed.send_replace(Some(result));
                });
                opened
            })
            .clone();
        loop {
            if let Some(result) = opened.borrow().clone() {
                return result;
            }
            opened.changed().await.map_err(|_| {
                AgentRunError::PrepareError("root opening supervisor failed".into())
            })?;
        }
    }
    #[cfg(test)]
    pub(super) async fn run_with_stop(
        &self,
        user_input: Vec<UserContent>,
        max_turns: usize,
        stop_requested: Option<CancellationToken>,
        run_id: &str,
    ) -> Result<AgentRunResult, AgentRunError> {
        if max_turns == 0 {
            return Err(AgentRunError::MaxTurnsIllegal);
        }
        let runtime = self.runtime().await?;
        let (run, _) = runtime
            .start_with_id(
                run_id.into(),
                InputSubmission::new(user_input),
                RunLimits {
                    max_steps: max_turns,
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| AgentRunError::PrepareError(e.to_string()))?;
        let cancellation = stop_requested.unwrap_or_default();
        let outcome = tokio::select! {
            _ = cancellation.cancelled() => { run.request_stop(StopReason::User); run.wait().await },
            result = run.wait() => result,
        }.map_err(|e| AgentRunError::CompletionError(e.to_string()))?;
        outcome_result(outcome)
    }
}

pub(super) fn outcome_result(
    outcome: dolores_core::agent::RunOutcome,
) -> Result<AgentRunResult, AgentRunError> {
    let status = match outcome.resolution() {
        EndIntent::Completed => AgentRunStatus::Completed,
        EndIntent::Interrupted(_) => AgentRunStatus::Interrupted,
        EndIntent::Limited(ref reason) if reason == "max_steps" => AgentRunStatus::MaxTurns,
        EndIntent::Limited(_) => AgentRunStatus::BudgetExhausted,
        EndIntent::Failed(failure) => {
            return Err(match failure.kind.as_str() {
                "protocol" | "provider_cancelled" => AgentRunError::ProtocolError(failure.message),
                "partial_response" => AgentRunError::PartialCompletionError(failure.message),
                "context_limit" => {
                    AgentRunError::context_limit(None, None, "provider", failure.message)
                }
                _ => AgentRunError::CompletionError(failure.message),
            });
        }
    };
    Ok(AgentRunResult {
        status,
        final_answer: outcome.final_answer,
    })
}

#[cfg(test)]
use super::model_port::{
    apply_parallel_tool_call_hint, tool_execution_ext_data, tool_result_message,
};
#[cfg(test)]
use crate::model::ApiProtocol;
#[cfg(test)]
use rig_core::message::{AssistantContent, Text, ToolCall, ToolResultContent};
#[cfg(test)]
use serde_json::{Value, json};
#[cfg(test)]
mod protocol_tests;

#[cfg(test)]
mod outcome_tests {
    use super::*;
    use dolores_core::agent::RunOutcome;

    #[test]
    fn host_result_uses_the_settled_verdict_for_every_intent() {
        for intent in [
            EndIntent::Completed,
            EndIntent::Interrupted(StopReason::User),
            EndIntent::Limited("budget".into()),
            EndIntent::Failed("failure".into()),
        ] {
            for cleanup in [false, true] {
                for unknown in [false, true] {
                    let outcome = RunOutcome {
                        answer_message_ids: vec![],
                        run_id: "run".into(),
                        intent: intent.clone(),
                        final_answer: "answer".into(),
                        steps: 1,
                        cleanup_errors: if cleanup {
                            vec!["cleanup".into()]
                        } else {
                            vec![]
                        },
                        unknown_effects: if unknown { vec!["work".into()] } else { vec![] },
                    };
                    let failed = matches!(outcome.resolution(), EndIntent::Failed(_));
                    assert_eq!(outcome_result(outcome.clone()).is_err(), failed);
                    if outcome.is_completed() {
                        assert_eq!(
                            outcome_result(outcome).unwrap().status,
                            AgentRunStatus::Completed
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rig_core::message::{ToolFunction, ToolName};

    #[test]
    fn parallel_tool_hint_requires_a_parallel_limit_and_compatible_protocol() {
        for limit in [0, 1] {
            let mut params = json!({});
            apply_parallel_tool_call_hint(&mut params, ApiProtocol::OpenAiChatCompletions, limit);
            assert!(params.get("parallel_tool_calls").is_none());
        }

        for protocol in [
            ApiProtocol::OpenAiChatCompletions,
            ApiProtocol::OpenAiResponses,
        ] {
            let mut params = json!({});
            apply_parallel_tool_call_hint(&mut params, protocol, 4);
            assert_eq!(params["parallel_tool_calls"], true);
        }

        let mut anthropic_params = json!({});
        apply_parallel_tool_call_hint(&mut anthropic_params, ApiProtocol::AnthropicMessages, 4);
        assert!(anthropic_params.get("parallel_tool_calls").is_none());

        let mut explicit = json!({ "parallel_tool_calls": false });
        apply_parallel_tool_call_hint(&mut explicit, ApiProtocol::OpenAiResponses, 4);
        assert_eq!(explicit["parallel_tool_calls"], false);
    }

    #[test]
    fn tool_result_preserves_responses_call_id() {
        let tool_call = ToolCall::from_wire(
            "call_123",
            ToolFunction::new(
                ToolName::new("read_file").unwrap(),
                json!({"path": "README.md"}),
            ),
        );

        let message = tool_result_message(
            &tool_call,
            vec![ToolResultContent::Text(Text::new("contents"))],
            true,
        );
        let Message::User { content } = message else {
            panic!("expected a user tool-result message")
        };
        let Some(UserContent::ToolResult(result)) = content.first() else {
            panic!("expected a tool result")
        };
        assert_eq!(result.call.wire().as_ref(), "call_123");
        assert_eq!(result.call.wire().as_ref(), "call_123");
        assert!(!result.is_error);
    }

    #[test]
    fn tool_execution_metadata_records_the_outcome() {
        assert_eq!(tool_execution_ext_data(true)["tool_execution"]["ok"], true);
        assert_eq!(
            tool_execution_ext_data(false)["tool_execution"]["ok"],
            false
        );
    }
}

impl Drop for ExecutionAgent {
    fn drop(&mut self) {
        if let (Ok(runtime), Some(mut opened)) = (
            tokio::runtime::Handle::try_current(),
            self.runtime.get().cloned(),
        ) {
            runtime.spawn(async move {
                loop {
                    let result = opened.borrow().clone();
                    if let Some(result) = result {
                        if let Ok(actor) = result {
                            let _ = actor
                                .shutdown_until(
                                    tokio::time::Instant::now() + std::time::Duration::from_secs(5),
                                )
                                .await;
                        }
                        break;
                    }
                    if opened.changed().await.is_err() {
                        break;
                    }
                }
            });
        }
    }
}
