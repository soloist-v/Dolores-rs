use super::*;

#[async_trait::async_trait]
impl ToolPlan for FrozenStep {
    fn execution_mode(&self, call: &ToolCall) -> ExecutionMode {
        if (call.function.name.as_str() == crate::tools::agent::NAME
            && call.function.arguments.get("action").and_then(Value::as_str) == Some("wait")) || self
            .plan
            .get(call.function.name.as_str())
            .is_some_and(|tool| tool.execution_mode() == ToolExecutionMode::Barrier)
        {
            ExecutionMode::Barrier
        } else {
            ExecutionMode::Concurrent
        }
    }
    async fn execute(&self, tool_call: ToolCall, work: WorkContext) -> Result<ToolObservation> {
        work.wait_for_admission().await?;
        let invocation = Invocation {
            invocation_id: work.work_id.clone(),
            request_id: self.plan.id().to_string(),
            agent_id: self.id.clone(),
            tool_call_id: tool_call.id.to_string(),
            tool_name: tool_call.function.name.to_string(),
            run_id: work.run_id.clone(),
            workspace_root: self.workspace_root.clone(),
            private_dir: self.private_dir.clone(),
            scope: self.scope.clone(),
            binding: None,
            leases: Arc::new(vec![]),
            mcp_bindings: Arc::default(),
            stop_requested: Some(work.cancellation.clone()),
            admission: Some(work.clone()),
            model_binding: Some((self.model.clone(), self.model_profile.clone())),
        };
        let result = self
            .plan
            .dispatch(
                tool_call.function.name.as_str(),
                invocation,
                Value::Object(tool_call.function.arguments.clone()),
            )
            .await;
        let unknown_effects = if result.as_ref().err().is_some_and(|e| {
            matches!(
                e.downcast_ref::<crate::tools::ToolError>(),
                Some(crate::tools::ToolError::OutcomeUnknown(_))
            )
        }) {
            vec![work.work_id.clone()]
        } else {
            vec![]
        };
        let ok = result.is_ok();
        let output = result.unwrap_or_else(|e| ToolOutput::Text(e.to_string()));
        let mut metadata = tool_execution_ext_data(ok);
        metadata["is_end"] = json!(true);
        metadata["invocation_id"] = json!(work.work_id);
        metadata["request_id"] = json!(self.plan.id());
        metadata["runtime"] = json!(self.scope.domain.work(&work.work_id));
        let messages = vec![RecordedMessage {
            id: dolores_core::agent::new_id(),
            message: tool_result_message(&tool_call, output.result(), ok),
            metadata,
            synthetic_by: None,
            final_response: false,
        }];
        let new_context = if ok {
            output.new_context_summary().map(|summary| {
                let mut record = RecordedMessage::from(Message::user(summary.to_string()));
                record.synthetic_by = Some("new_context".into());
                record.metadata = json!({"runtime_work_id":work.work_id});
                vec![record]
            })
        } else {
            None
        };
        Ok(ToolObservation {
            messages,
            new_context,
            unknown_effects,
        })
    }
}
pub(in crate::agent) fn tool_result_message(
    tool_call: &ToolCall,
    content: Vec<ToolResultContent>,
    ok: bool,
) -> Message {
    Message::User {
        content: vec![UserContent::ToolResult(ToolResult {
            call: tool_call.id.clone(),
            name: tool_call.function.name.clone(),
            content,
            is_error: !ok,
        })],
    }
}

pub(in crate::agent) fn tool_execution_ext_data(ok: bool) -> Value {
    json!({
        "tool_execution": {
            "ok": ok,
        },
    })
}
