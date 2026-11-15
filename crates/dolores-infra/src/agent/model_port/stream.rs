use super::*;
use futures_util::StreamExt;

impl FrozenStep {
    pub(super) async fn collect_stream(&self, context: &WorkContext) -> Result<CollectedResponse> {
        let request = self.request.clone();
        let cancel = context.cancellation.clone();
        let mut invocation = Invocation {
            invocation_id: context.work_id.clone(),
            request_id: self.plan.id().into(),
            agent_id: self.id.clone(),
            run_id: context.run_id.clone(),
            tool_call_id: String::new(),
            tool_name: "model_request".into(),
            workspace_root: self.workspace_root.clone(),
            private_dir: self.private_dir.clone(),
            scope: self.scope.clone(),
            binding: None,
            leases: Arc::new(vec![]),
            mcp_bindings: Arc::default(),
            stop_requested: Some(cancel.clone()),
            admission: Some(context.clone()),
            model_binding: None,
        };
        let ticket = self
            .scope
            .domain
            .admit(&invocation)
            .map_err(|error| AgentRunError::CompletionError(error.to_string()))?;
        let mut received = false;
        let mut dispatched = false;
        let mut observed = vec![];
        let mut partial = Vec::new();
        let reading = async {
            invocation.leases = Arc::new(
                self.plan
                    .leases()
                    .await
                    .map_err(|error| AgentRunError::ProtocolError(error.to_string()))?,
            );
            let _io = self
                .scope
                .domain
                .io
                .clone()
                .acquire_owned()
                .await
                .map_err(|error| AgentRunError::ProtocolError(error.to_string()))?;
            loop {
                context
                    .wait_for_admission()
                    .await
                    .map_err(|_| AgentRunError::StreamCancel)?;
                match self.scope.domain.begin_authorized(
                    &ticket,
                    &invocation,
                    self.plan.provider_bindings().map(|tool| tool.name()),
                ) {
                    Err(error)
                        if error
                            .downcast_ref::<RuntimeError>()
                            .is_some_and(|error| error.kind == "input_pending") =>
                    {
                        continue;
                    }
                    other => {
                        other.map_err(|error| AgentRunError::ProtocolError(error.to_string()))?;
                        break;
                    }
                }
            }
            let mut unknown = vec![];
            dispatched = true;
            let mut stream = self
                .model
                .inner
                .stream(request)
                .map_err(|error| AgentRunError::CompletionError(error.to_string()))?;
            while let Some(item) = stream.next().await {
                let item = item.map_err(|error| {
                    map_rig_stream_error("model stream failed", &error)
                        .unwrap_or_else(|| AgentRunError::CompletionError(error.to_string()))
                })?;
                received = true;
                observed.push(serde_json::to_value(&item).unwrap_or(Value::Null));
                match item {
                    Item::Event(StreamEvent::Text { text, .. }) => {
                        append_partial(&mut partial, false, &text);
                        let chunk = StreamContent::Text(Text::from(text));
                        self.persist_preview(context, &chunk).await?;
                    }
                    Item::Event(StreamEvent::Reasoning { part, text }) => {
                        append_partial(&mut partial, true, &text);
                        let chunk = StreamContent::ReasoningDelta {
                            id: Some(part.index().to_string()),
                            reasoning: text,
                        };
                        self.persist_preview(context, &chunk).await?;
                    }
                    Item::Unknown(value) => unknown.push(value),
                    Item::Event(_) => {}
                }
                crate::events::notify::service_notify(
                    ServiceNotification::conversation_delta_changed(&self.id),
                );
            }
            let response = stream
                .finish()
                .await
                .map_err(|error| AgentRunError::CompletionError(error.to_string()))?;
            Ok(CollectedResponse {
                response,
                unknown,
                invocation_id: invocation.invocation_id.clone(),
            })
        };
        let result = tokio::select! {
            _ = self.scope.cancelled() => Err(AgentRunError::StreamCancel),
            _ = cancel.cancelled() => Err(AgentRunError::StreamCancel),
            result = reading => result,
        };
        drop(invocation);
        drop(ticket);
        match result {
            Ok(response) => Ok(response),
            Err(error) => {
                let mut failure = RuntimeError::from(error);
                if dispatched && self.plan.has_provider_execution() {
                    failure.unknown_effects.push(context.work_id.clone());
                }
                if received && !partial.is_empty() {
                    failure.retryable = false;
                    if failure.kind == "model" {
                        failure.kind = "partial_response".into();
                    }
                    let mut assistant = rig_core::message::AssistantMessage::new(partial);
                    assistant.stop = Some(rig_core::message::StopReason::Aborted(
                        "partial stream; external outcome unconfirmed".into(),
                    ));
                    failure.observations.push(RecordedMessage {
                        id: crate::storage::conversation::preview::message_id(&context.work_id),
                        message: Message::Assistant(assistant), synthetic_by: None, final_response: false,
                        metadata: json!({"is_end":true,"protocol":{"version":1,"endpoint":self.model.base_url,"model":self.model.api_model,"api":self.model.api_protocol(),"request_id":self.plan.id(),"partial":true,"events":observed}}),
                    });
                }
                Err(failure)
            }
        }
    }
    async fn persist_preview(
        &self,
        context: &WorkContext,
        chunk: &StreamContent,
    ) -> std::result::Result<(), AgentRunError> {
        if let Ok(session) = self.scope.session() {
            crate::storage::conversation::preview::append(
                session.conversation_pool(),
                &context.work_id,
                chunk,
            )
            .await
            .map_err(|e| AgentRunError::ProtocolError(format!("persist stream: {e}")))?;
        }
        Ok(())
    }
}

fn append_partial(parts: &mut Vec<AssistantContent>, reasoning: bool, text: &str) {
    match (parts.last_mut(), reasoning) {
        (Some(AssistantContent::Text(part)), false) => part.text.push_str(text),
        (Some(AssistantContent::Reasoning(part)), true) => part.text.push_str(text),
        (_, false) => parts.push(AssistantContent::Text(Text::new(text))),
        (_, true) => parts.push(AssistantContent::Reasoning(
            rig_core::message::Reasoning::new(text),
        )),
    }
}

fn map_rig_stream_error(context: &str, err: &impl std::fmt::Display) -> Option<AgentRunError> {
    let message = format!("{context}: {err}");
    if looks_like_context_limit_error(&message) {
        Some(AgentRunError::context_limit(
            None, None, "provider", message,
        ))
    } else {
        None
    }
}

fn looks_like_context_limit_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("context length")
        || lower.contains("context limit")
        || lower.contains("context window")
        || lower.contains("maximum context")
        || lower.contains("too many tokens")
        || (lower.contains("token") && lower.contains("limit"))
}
