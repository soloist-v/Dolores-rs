use super::*;

#[async_trait::async_trait]
impl ModelRequest for FrozenStep {
    async fn invoke(&self, work: WorkContext) -> Result<ModelObservation> {
        work.wait_for_admission().await?;
        let collected = self.collect_stream(&work).await?;
        let CollectedResponse {
            mut response,
            unknown,
            invocation_id,
        } = collected;
        let outcome = crate::model::tools::turn_outcome(&response);
        if outcome == crate::model::tools::TurnOutcome::Continue {
            response = response.accept_unknown_finish_reasons(true);
        }
        let message = response
            .message()
            .unwrap_or_else(|| Message::Assistant(response.head()));
        let mut metadata = json!({"is_end_assistant_message":true});
        metadata["is_end"] = json!(true);
        let mut response_info = serde_json::to_value(&response)
            .map_err(|e| RuntimeError::new("protocol", e.to_string()))?;
        let wire = response_info
            .as_object_mut()
            .unwrap()
            .remove("raw")
            .unwrap_or(Value::Null);
        response_info.as_object_mut().unwrap().remove("choice");
        response_info.as_object_mut().unwrap().remove("usage");
        metadata["protocol"] = json!({"version":1,"endpoint":self.model.base_url,"model":self.model.api_model,"api":self.model.api_protocol(),"request_revision":self.plan.revision(),"request_id":self.plan.id(),"invocation_id":invocation_id,"work":self.scope.domain.work(&invocation_id),"response":response_info,"wire":wire,"unknown_events":unknown});
        if response.usage.is_reported() {
            metadata["usage"] = json!(crate::agent::usage::Usage {
                usage: response.usage,
                profile: UsageProfile {
                    max_context_tokens: self.model_profile.max_context_tokens,
                    max_completion_tokens: self.model_profile.max_completion_tokens
                }
            });
        }
        if response.usage.context_tokens().unwrap_or(0)
            > self.model_profile.max_context_tokens.unwrap_or(usize::MAX) as u64
        {
            self.scope.view.lock().enable(new_context::NAME);
        }
        let recorded = RecordedMessage {
            id: dolores_core::agent::new_id(),
            message,
            metadata,
            synthetic_by: None,
            final_response: outcome == crate::model::tools::TurnOutcome::Completed,
        };
        let decision = match outcome {
            crate::model::tools::TurnOutcome::Completed => ModelDecision::Complete,
            crate::model::tools::TurnOutcome::Continue => ModelDecision::Continue,
            crate::model::tools::TurnOutcome::Budget => {
                ModelDecision::Limited("provider_budget".into())
            }
            crate::model::tools::TurnOutcome::Failed(error) => {
                let mut e = RuntimeError::new("protocol", error);
                e.observations.push(rejected_turn(recorded, &e.message));
                return Err(e);
            }
            crate::model::tools::TurnOutcome::Cancelled => {
                let mut e =
                    RuntimeError::new("provider_cancelled", "provider aborted the response");
                e.observations.push(recorded);
                return Err(e);
            }
            _ => ModelDecision::Tools,
        };
        ModelObservation::new(recorded.clone(), decision).map_err(|mut error| {
            error
                .observations
                .push(rejected_turn(recorded, &error.message));
            error
        })
    }
}

fn rejected_turn(mut recorded: RecordedMessage, reason: &str) -> RecordedMessage {
    // Keep diagnostics, never replay a structurally invalid provider turn.
    if let Message::Assistant(assistant) = &mut recorded.message {
        assistant.stop = Some(rig_core::message::StopReason::Aborted(reason.into()));
    }
    recorded.final_response = false;
    recorded.metadata["protocol"]["invalid"] = json!(true);
    recorded
}
