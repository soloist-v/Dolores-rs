use super::*;
use crate::{
    database::model::ConversationData,
    model::{ApiProtocol, create_completion_model},
};
use rig_core::message::{AssistantContent, Origin, ToolCall, ToolFunction, ToolName};
use serde_json::json;

fn response(api: &'static str, raw: Value) -> CompletionResponse {
    CompletionResponse::new(
        vec![],
        Default::default(),
        Origin::new(api, "fixture", "fixture-model"),
        raw,
    )
}
#[test]
fn normalized_stop_does_not_lose_provider_pause_or_execute_truncated_calls() {
    let mut paused = response("anthropic.messages", json!({"stop_reason":"pause_turn"}))
        .with_finish_reason(FinishReason::Stop);
    assert_eq!(turn_outcome(&paused), TurnOutcome::Continue);
    paused
        .choice
        .push(AssistantContent::ToolCall(ToolCall::from_wire(
            "call_1",
            ToolFunction::new(ToolName::new("lookup").unwrap(), json!({})),
        )));
    assert_eq!(turn_outcome(&paused), TurnOutcome::ClientTools);
    assert_eq!(
        turn_outcome(&paused.with_finish_reason(FinishReason::Length)),
        TurnOutcome::Budget
    );
    let complete = response("openai.responses", json!({})).with_finish_reason(FinishReason::Stop);
    assert_eq!(turn_outcome(&complete), TurnOutcome::Completed);
}
#[test]
fn unknown_stop_reasons_fail_even_if_sdk_would_accept_them() {
    let unknown = response("openai.chat", json!({}))
        .with_finish_reason(FinishReason::Other("pause_turn".into()))
        .accept_unknown_finish_reasons(true);
    assert!(matches!(turn_outcome(&unknown), TurnOutcome::Failed(_)));
}
#[test]
fn additional_parameters_cannot_replace_runtime_bindings_or_history() {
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
        let mut params = json!({});
        params[key] = Value::Null;
        assert!(validate_additional_params(&params).is_err(), "{key}");
    }
    assert!(validate_additional_params(&json!({"reasoning":{"effort":"high"}})).is_ok());
}
#[test]
fn endpoint_boundary_projects_replay_without_modifying_original_log() {
    let message = history_fixture();
    let saved = serde_json::to_value(&message).unwrap();
    let mut rows = vec![ConversationData::from_message(
        chrono::Utc::now(),
        0,
        "run-1",
        message,
        None,
        false,
        Some(json!({"protocol":{"endpoint":"https://api.openai.com/v1"}})),
    )];
    let target = create_completion_model(
        ApiProtocol::OpenAiResponses,
        "https://api.openai.com/v1/",
        "fixture",
        "fixture-model",
    )
    .unwrap();
    replay::for_endpoint(&mut rows, &target);
    assert_eq!(serde_json::to_value(&rows[0].message).unwrap(), saved);
    let original = rows.clone();
    let target = create_completion_model(
        ApiProtocol::OpenAiResponses,
        "https://different.example/v1",
        "fixture",
        "fixture-model",
    )
    .unwrap();
    replay::for_endpoint(&mut rows, &target);
    let rig_core::message::Message::Assistant(projected) = &rows[0].message else {
        panic!("assistant")
    };
    assert!(projected.origin.is_none());
    assert!(
        !projected
            .content
            .iter()
            .any(|block| matches!(block, AssistantContent::Opaque(_)))
    );
    assert_eq!(serde_json::to_value(&original[0].message).unwrap(), saved);
}
