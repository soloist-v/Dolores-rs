//! Verified protocol compilation and lossless history boundaries.
pub mod replay;
use crate::model::{ApiProtocol, RigCompletionModel};
use crate::tools::ProviderCapability;
use anyhow::{Result, bail};
use rig_core::completion::{CompletionResponse, FinishReason, ProviderToolDefinition};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchMode {
    #[default]
    Local,
    Native,
    Auto,
}

impl RigCompletionModel {
    /// API compatibility alone never opts an endpoint into hosted execution.
    pub fn supports_native_tools(&self) -> bool {
        let Ok(url) = url::Url::parse(&self.base_url) else {
            return false;
        };
        url.scheme() == "https"
            && match self.api_protocol() {
                ApiProtocol::OpenAiResponses => url.host_str() == Some("api.openai.com"),
                ApiProtocol::AnthropicMessages => url.host_str() == Some("api.anthropic.com"),
                _ => false,
            }
    }
    pub(crate) fn hosted_tool(
        &self,
        capability: &ProviderCapability,
    ) -> Result<ProviderToolDefinition> {
        if !self.supports_native_tools() {
            bail!("native tools require a supported provider endpoint and protocol")
        }
        match capability {
            ProviderCapability::WebSearch { options } => {
                let mut definition = match self.api_protocol() {
                    ApiProtocol::OpenAiResponses => ProviderToolDefinition::new("web_search"),
                    ApiProtocol::AnthropicMessages => {
                        ProviderToolDefinition::new("web_search_20250305")
                            .with_config("name", Value::String("web_search".into()))
                    }
                    _ => unreachable!(),
                };
                if let Some(options) = options.as_object() {
                    for (key, value) in options {
                        if matches!(key.as_str(), "type" | "name") {
                            bail!("native tool identity is reserved")
                        }
                        definition.config.insert(key.clone(), value.clone());
                    }
                }
                Ok(definition)
            }
        }
    }
}

/// Whether to finish, return client results, or resume an interrupted server turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnOutcome {
    Completed,
    ClientTools,
    Continue,
    Budget,
    Cancelled,
    Failed(String),
}
pub fn turn_outcome(response: &CompletionResponse) -> TurnOutcome {
    if has_duplicate_client_ids(response) {
        return TurnOutcome::Failed(
            "provider returned duplicate client tool call identities".into(),
        );
    }
    if let Some(error) = &response.error {
        return TurnOutcome::Failed(error.clone());
    }
    if response.aborted.is_some() {
        return TurnOutcome::Cancelled;
    }
    if response.unfinished_calls().next().is_some()
        || response.finish_reason() == Some(FinishReason::Length)
    {
        return TurnOutcome::Budget;
    }
    // Rig normalizes Anthropic pause_turn to Stop. Its raw document retains
    // the provider distinction required to resume a hosted tool loop.
    if response.origin.api.as_str() == "anthropic.messages"
        && response.raw.get("stop_reason").and_then(Value::as_str) == Some("pause_turn")
    {
        return if response.tool_calls().next().is_some() {
            TurnOutcome::ClientTools
        } else {
            TurnOutcome::Continue
        };
    }
    match response.finish_reason() {
        Some(FinishReason::Length) => TurnOutcome::Budget,
        Some(FinishReason::ContentFilter) => {
            TurnOutcome::Failed("provider filtered the response".into())
        }
        Some(FinishReason::Other(reason))
            if reason == "pause_turn" && response.origin.api.as_str() == "anthropic.messages" =>
        {
            if response.tool_calls().next().is_some() {
                TurnOutcome::ClientTools
            } else {
                TurnOutcome::Continue
            }
        }
        Some(FinishReason::Other(reason)) => {
            TurnOutcome::Failed(format!("unsupported provider finish reason: {reason}"))
        }
        _ if response.tool_calls().next().is_some() => TurnOutcome::ClientTools,
        Some(FinishReason::Stop) => TurnOutcome::Completed,
        Some(FinishReason::ToolCalls) => {
            TurnOutcome::Failed("provider requested tools without complete client calls".into())
        }
        _ => TurnOutcome::Failed("provider omitted a supported finish reason".into()),
    }
}

// The SDK's stream assembler can coalesce equal call identities. Validate the
// final provider envelope as well, before that normalization can hide ambiguity.
fn has_duplicate_client_ids(response: &CompletionResponse) -> bool {
    let (parts, kind, key) = match response.origin.api.as_str() {
        "openai.responses" => (response.raw.get("output"), Some("function_call"), "call_id"),
        "anthropic.messages" => (response.raw.get("content"), Some("tool_use"), "id"),
        "openai.chat" => (
            response.raw.pointer("/choices/0/message/tool_calls"),
            None,
            "id",
        ),
        _ => return false,
    };
    let mut seen = std::collections::HashSet::new();
    parts
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|part| {
            kind.is_none_or(|kind| part.get("type").and_then(Value::as_str) == Some(kind))
        })
        .filter_map(|part| part.get(key).and_then(Value::as_str))
        .filter(|id| !id.is_empty())
        .any(|id| !seen.insert(id))
}

#[cfg(test)]
mod tests;

pub fn validate_additional_params(params: &Value) -> Result<()> {
    if let Some(params) = params.as_object() {
        for key in [
            "tools",
            "tool_choice",
            "parallel_tool_calls",
            "functions",
            "function_call",
            "messages",
            "input",
            "previous_response_id",
        ] {
            if params.contains_key(key) {
                bail!("{key} is owned by the tool runtime; use typed tool options")
            }
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn history_fixture() -> rig_core::message::Message {
    use rig_core::message::{
        AssistantContent, AssistantMessage, Message, Opaque, Origin, Reasoning, Text, ToolCall,
        ToolFunction, ToolName,
    };
    let blocks = vec![
        AssistantContent::Reasoning(Reasoning::new("summary")).with_native(serde_json::json!({"type":"reasoning", "id":"rs_123", "summary":[{"type":"summary_text", "text":"summary"}], "encrypted_content":"opaque-reasoning"})),
        AssistantContent::Opaque(Opaque { item: serde_json::json!({"type":"web_search_call", "id":"ws_1", "status":"completed", "action":{"type":"search", "query":"rig"}}), replay: true }),
        AssistantContent::Text(Text::new("Hello")).with_native(serde_json::json!({"type":"message", "id":"msg_123", "role":"assistant", "content":[{"type":"output_text", "text":"Hello", "annotations":[]}]})),
        AssistantContent::ToolCall(ToolCall::from_wire("call_123", ToolFunction::new(ToolName::new("lookup").unwrap(), serde_json::json!({"q":"rig"})))).with_native(serde_json::json!({"type":"function_call", "id":"fc_123", "call_id":"call_123", "name":"lookup", "arguments":"{\"q\":\"rig\"}"})),
    ];
    let mut message = AssistantMessage::new(blocks);
    message.origin = Some(Origin::new("openai.responses", "openai", "gpt-4.1"));
    message.stop = Some(rig_core::message::StopReason::ToolUse);
    Message::Assistant(message)
}
