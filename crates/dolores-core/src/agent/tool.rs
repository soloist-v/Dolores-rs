//! Settle one host call before its journal commit. Even a prevented call has a
//! correlated result; an observer/restart never has to infer its outcome later.
use super::{ports::ToolPlan, *};
use futures_util::FutureExt;
use rig_core::message::{Message, Text, ToolCall, ToolResultContent, UserContent};
use std::panic::AssertUnwindSafe;

pub(super) async fn execute(
    tools: &dyn ToolPlan,
    call: &ToolCall,
    context: WorkContext,
) -> Result<ToolObservation> {
    let work_id = context.work_id.clone();
    let mut invoked = false;
    let result = AssertUnwindSafe(async {
        context.wait_for_admission().await?;
        if call.function.invalid_arguments.is_some() {
            return Err(RuntimeError::new(
                "invalid_arguments",
                "tool arguments must be a complete JSON object",
            ));
        }
        invoked = true;
        let observation = tools.execute(call.clone(), context).await?;
        if let Err(mut error) = observation.validate_for(call) {
            error.unknown_effects = vec![work_id.clone()];
            return Err(error);
        }
        Ok(observation)
    })
    .catch_unwind()
    .await
    .unwrap_or_else(|_| {
        let mut error = RuntimeError::new("driver_panic", "tool driver panicked");
        if invoked {
            error.unknown_effects.push(work_id);
        }
        Err(error)
    });
    match result {
        Ok(observation) => Ok(observation),
        Err(error)
            if error.kind == "input_pending"
                && error.unknown_effects.is_empty()
                && error.observations.is_empty() =>
        {
            Err(error)
        }
        Err(error) => Ok(failed(call, error)),
    }
}

impl ToolObservation {
    /// Correlation is a runtime invariant, including for custom host ports.
    pub(crate) fn validate_for(&self, call: &ToolCall) -> Result<()> {
        let mut results = 0;
        for entry in &self.messages {
            let Message::User { content } = &entry.message else {
                return Err(RuntimeError::new(
                    "tool_protocol",
                    "tool observations must contain results or synthetic user input",
                ));
            };
            let result_parts = content
                .iter()
                .filter(|part| matches!(part, UserContent::ToolResult(_)))
                .count();
            if result_parts > 0 && result_parts != content.len() {
                return Err(RuntimeError::new(
                    "tool_protocol",
                    "tool results and synthetic user input must be separate messages",
                ));
            }
            if result_parts == 0 && results == 0 && !content.is_empty() {
                return Err(RuntimeError::new(
                    "tool_protocol",
                    "synthetic input must follow its correlated result",
                ));
            }
            for part in content {
                if let UserContent::ToolResult(result) = part {
                    if result.call != call.id || result.name != call.function.name {
                        return Err(RuntimeError::new(
                            "tool_protocol",
                            "tool result does not match its invocation",
                        ));
                    }
                    results += 1;
                }
            }
        }
        if results != 1 {
            return Err(RuntimeError::new(
                "tool_protocol",
                "each tool invocation must settle exactly one correlated result",
            ));
        }
        Ok(())
    }
}

/// Put all results before synthetic input within each consecutive user group.
/// This preserves provider rules when several parallel tools return images or
/// follow-up context. Assistant/native reasoning blocks are never rearranged.
pub fn order_tool_messages(messages: Vec<RecordedMessage>) -> Vec<RecordedMessage> {
    let mut ordered = Vec::with_capacity(messages.len());
    let mut synthetic = Vec::new();
    for message in messages {
        match &message.message {
            Message::User { content }
                if !content.is_empty()
                    && content
                        .iter()
                        .all(|part| matches!(part, UserContent::ToolResult(_))) =>
            {
                ordered.push(message)
            }
            Message::User { .. } => synthetic.push(message),
            _ => {
                ordered.append(&mut synthetic);
                ordered.push(message);
            }
        }
    }
    ordered.append(&mut synthetic);
    ordered
}

pub(super) fn failed(call: &ToolCall, error: RuntimeError) -> ToolObservation {
    let mut result = call.result(vec![ToolResultContent::Text(Text::new(error.to_string()))]);
    result.is_error = true;
    let mut message = RecordedMessage::from(Message::User {
        content: vec![UserContent::ToolResult(result)],
    });
    message.metadata = serde_json::json!({"is_end":true,"tool_execution":{"ok":false},"runtime_error":{"kind":error.kind,"message":error.message}});
    ToolObservation {
        messages: vec![message],
        new_context: None,
        unknown_effects: error.unknown_effects,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rig_core::message::{ToolFunction, ToolName};

    #[test]
    fn persisted_context_requests_survive_the_name_change() {
        let legacy = serde_json::json!({
            "messages": [],
            "reset_context": [RecordedMessage::from(Message::user("continue the same task"))],
            "unknown_effects": ["unconfirmed"]
        });
        let restored: ToolObservation = serde_json::from_value(legacy).unwrap();
        let current = serde_json::to_value(&restored).unwrap();
        assert_eq!(
            current["new_context"],
            serde_json::to_value(&restored.new_context).unwrap()
        );
        assert!(current.get("reset_context").is_none());
        let restored: ToolObservation = serde_json::from_value(current).unwrap();
        assert_eq!(restored.new_context.unwrap().len(), 1);
        assert_eq!(restored.unknown_effects, vec!["unconfirmed"]);
    }

    #[test]
    fn parallel_results_precede_synthetic_context_in_one_atomic_adoption() {
        let result = |id: &str| {
            RecordedMessage::from(Message::User {
                content: vec![UserContent::ToolResult(
                    ToolCall::from_wire(
                        id,
                        ToolFunction::new(ToolName::new("inspect").unwrap(), serde_json::json!({})),
                    )
                    .result(vec![]),
                )],
            })
        };
        let thinking = RecordedMessage::from(Message::assistant("immutable response"));
        let messages = order_tool_messages(vec![
            thinking.clone(),
            result("a"),
            Message::user("synthetic a").into(),
            result("b"),
            Message::user("synthetic b").into(),
        ]);
        assert_eq!(
            serde_json::to_value(&messages[0].message).unwrap(),
            serde_json::to_value(&thinking.message).unwrap()
        );
        for (index, id) in [(1, "a"), (2, "b")] {
            assert!(
                matches!(&messages[index].message,Message::User{content} if matches!(&content[0],UserContent::ToolResult(result) if result.call.to_string()==id))
            );
        }
        assert_eq!(
            serde_json::to_value(&messages[3].message).unwrap(),
            serde_json::to_value(Message::user("synthetic a")).unwrap()
        );
    }
}
