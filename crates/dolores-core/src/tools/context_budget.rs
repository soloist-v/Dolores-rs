use crate::tools::core::error::ToolError;
use crate::tools::{
    ContextBudgetSnapshot, SideEffect, ToolHandler, ToolHandlerOutput, ToolInvocationContext,
    ToolSchema,
};
use async_trait::async_trait;
use rig_core::completion::Usage;
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::Arc;

const NAME: &str = "get_context_remaining";

#[derive(Clone)]
pub struct ContextBudgetTracker {
    inner: Arc<parking_lot::Mutex<ContextBudgetState>>,
}

struct ContextBudgetState {
    max_context_tokens: Option<usize>,
    reserved_completion_tokens: Option<usize>,
    used_tokens: Option<usize>,
    exact: bool,
    measured_at_turn: u64,
}

impl ContextBudgetTracker {
    pub fn new(
        max_context_tokens: Option<usize>,
        reserved_completion_tokens: Option<usize>,
    ) -> Self {
        Self {
            inner: Arc::new(parking_lot::Mutex::new(ContextBudgetState {
                max_context_tokens,
                reserved_completion_tokens,
                used_tokens: None,
                exact: false,
                measured_at_turn: 0,
            })),
        }
    }

    pub fn record_provider_usage(&self, usage: Usage) {
        if !usage.has_values() {
            return;
        }
        let mut state = self.inner.lock();
        state.used_tokens = Some(usage.input_tokens as usize);
        state.exact = true;
        state.measured_at_turn = state.measured_at_turn.saturating_add(1);
    }

    pub fn update_limits(
        &self,
        max_context_tokens: Option<usize>,
        reserved_completion_tokens: Option<usize>,
    ) {
        let mut state = self.inner.lock();
        state.max_context_tokens = max_context_tokens;
        state.reserved_completion_tokens = reserved_completion_tokens;
        state.used_tokens = None;
        state.exact = false;
    }

    pub fn mark_message_appended(&self, message: &impl Serialize) {
        let Ok(bytes) = serde_json::to_vec(message) else {
            self.inner.lock().exact = false;
            return;
        };
        let estimated_tokens = bytes.len().div_ceil(4).max(1);
        let mut state = self.inner.lock();
        state.used_tokens = state
            .used_tokens
            .map(|used| used.saturating_add(estimated_tokens));
        state.exact = false;
    }

    pub fn snapshot(&self) -> ContextBudgetSnapshot {
        let state = self.inner.lock();
        let remaining = state.max_context_tokens.and_then(|max| {
            state.used_tokens.map(|used| {
                max.saturating_sub(used)
                    .saturating_sub(state.reserved_completion_tokens.unwrap_or(0))
            })
        });
        ContextBudgetSnapshot {
            max_context_tokens: state.max_context_tokens,
            estimated_used_tokens: state.used_tokens,
            reserved_completion_tokens: state.reserved_completion_tokens,
            estimated_remaining_tokens: remaining,
            exact: state.exact,
            measured_at_turn: state.measured_at_turn,
        }
    }
}

pub fn create_context_budget_tool() -> Box<dyn ToolHandler> {
    Box::new(GetContextRemaining)
}

struct GetContextRemaining;

#[async_trait]
impl ToolHandler for GetContextRemaining {
    fn name(&self) -> &str {
        NAME
    }

    fn toolset(&self) -> &'static str {
        "context"
    }

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: NAME.to_string(),
            description: "Return the latest measured or estimated context-token budget. Null values mean the model or provider did not report enough information.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            strict: Some(true),
        }
    }

    async fn execute(
        &self,
        arguments: Value,
        ctx: &ToolInvocationContext,
    ) -> Result<ToolHandlerOutput, ToolError> {
        if !arguments.as_object().is_some_and(|value| value.is_empty()) {
            return Err(ToolError::InvalidArgs {
                tool: NAME.to_string(),
                message: "arguments must be an empty object".to_string(),
            });
        }
        Ok(ToolHandlerOutput::Json(
            serde_json::to_value(&ctx.context_budget)
                .map_err(|error| ToolError::other(error.to_string()))?,
        ))
    }

    fn parallel_safe(&self) -> bool {
        true
    }

    fn side_effect(&self) -> SideEffect {
        SideEffect::Read
    }

    fn idempotent(&self) -> bool {
        true
    }

    fn emoji(&self) -> &'static str {
        "\u{1f4ca}"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_usage_is_exact_until_a_message_is_appended() {
        let tracker = ContextBudgetTracker::new(Some(10_000), Some(1_000));
        let mut usage = Usage::new();
        usage.input_tokens = 4_000;
        usage.total_tokens = 4_100;
        tracker.record_provider_usage(usage);

        let measured = tracker.snapshot();
        assert!(measured.exact);
        assert_eq!(measured.estimated_remaining_tokens, Some(5_000));

        tracker.mark_message_appended(&json!({"message": "new content"}));
        let estimated = tracker.snapshot();
        assert!(!estimated.exact);
        assert!(estimated.estimated_used_tokens > measured.estimated_used_tokens);
    }

    #[test]
    fn unknown_limit_and_missing_usage_return_unknown_remaining() {
        let tracker = ContextBudgetTracker::new(None, Some(1_000));
        assert_eq!(tracker.snapshot().estimated_remaining_tokens, None);
        let tracker = ContextBudgetTracker::new(Some(10_000), Some(1_000));
        assert_eq!(tracker.snapshot().estimated_remaining_tokens, None);
    }

    #[tokio::test]
    async fn tool_returns_the_invocation_budget_snapshot() {
        let expected = ContextBudgetSnapshot {
            max_context_tokens: Some(10_000),
            estimated_used_tokens: Some(4_000),
            reserved_completion_tokens: Some(1_000),
            estimated_remaining_tokens: Some(5_000),
            exact: true,
            measured_at_turn: 3,
        };
        let ctx = ToolInvocationContext {
            context_budget: expected.clone(),
            ..ToolInvocationContext::for_tool(NAME)
        };

        let output = create_context_budget_tool()
            .execute(json!({}), &ctx)
            .await
            .unwrap();

        let ToolHandlerOutput::Json(value) = output else {
            panic!("expected JSON tool output");
        };
        assert_eq!(
            serde_json::from_value::<ContextBudgetSnapshot>(value).unwrap(),
            expected
        );
    }
}
