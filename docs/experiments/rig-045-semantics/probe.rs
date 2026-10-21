//! Executable observations of Rig 0.45 semantics, not Dolores regression tests.
use rig_core::completion::{CompletionRequest, CompletionResponse, FinishReason, Usage};
use rig_core::conversation::{Conversation, pairing};
use rig_core::message::{
    AssistantContent, AssistantMessage, CallId, Message, Origin, Text, ToolCall, ToolFunction,
    ToolName, ToolResultContent, UserContent,
};
use rig_core::tool::ToolOutput;

fn function(arguments: &str) -> ToolFunction {
    ToolFunction::parse(ToolName::new("read_file").unwrap(), arguments)
}

fn main() {
    let malformed = function(r#"{"path":"README.md""#);
    assert_eq!(malformed.arguments["path"].as_str(), Some("README.md"));
    assert!(malformed.invalid_arguments.is_some());
    println!("1. A populated arguments object can still be invalid JSON.");

    let output = ToolOutput::json(function(r#"{"path":"README.md"}"#).arguments_value());
    assert!(output.as_json().is_some());
    assert!(matches!(
        output.into_content()[0],
        ToolResultContent::Json { .. }
    ));
    println!("2. JSON tool output stays a typed JSON block.");

    let local = CallId::from_wire("");
    let reconstructed = CallId::from_wire(local.to_string());
    assert!(local.is_local());
    assert!(!reconstructed.is_local());
    assert_ne!(local, reconstructed);
    println!("3. Reconstructing a CallId from display text loses its provenance.");

    let origin = Origin::new("openai.responses", "openai", "example-model");
    let response = CompletionResponse::new(
        vec![AssistantContent::Text(Text::new("answer"))],
        Usage::default(),
        origin.clone(),
        function("{}").arguments_value(),
    )
    .with_finish_reason(FinishReason::Stop);
    let Some(Message::Assistant(turn)) = response.message() else {
        panic!("non-empty choice must produce a message");
    };
    assert_eq!(turn.origin.as_ref(), Some(&origin));
    assert!(turn.stop.is_some());
    let rebuilt = AssistantMessage::new(response.choice.clone());
    assert!(rebuilt.origin.is_none() && rebuilt.stop.is_none());
    println!("4. Rebuilding a message from choice alone loses origin and stop.");

    let call = ToolCall::from_wire("call_1", function(r#"{"path":"README.md"}"#));
    let incomplete = CompletionResponse::new(
        vec![AssistantContent::ToolCall(call.clone())],
        Usage::default(),
        origin,
        function("{}").arguments_value(),
    )
    .with_finish_reason(FinishReason::Length)
    .with_unfinished_calls([call.id.clone()]);
    assert_eq!(incomplete.tool_calls().count(), 1);
    assert_eq!(incomplete.unfinished_calls().count(), 1);
    assert!(
        incomplete
            .tool_calls()
            .next()
            .unwrap()
            .function
            .invalid_arguments
            .is_none()
    );
    println!("5. A parsed call with valid arguments can still be unfinished.");

    let answer = UserContent::ToolResult(call.result(vec![ToolResultContent::text("done")]));
    let ids = [call.id.clone(), call.id.clone()];
    assert!(pairing::answers(&ids, std::slice::from_ref(&answer)).is_err());
    assert!(pairing::answers(&ids, &[answer.clone(), answer]).is_ok());
    println!("6. Repeated wire call ids are matched by occurrence, not a set.");

    let mut conversation = Conversation::new();
    conversation.push(Message::user("question"));
    conversation.push(response.message().unwrap());
    let mut folded = Conversation::new();
    for change in conversation.take_unsaved() {
        folded.apply(&change).unwrap();
    }
    assert_eq!(folded, conversation);
    println!("7. Conversation changes fold back into the same message identities.");

    let (last, prefix) = conversation.messages().split_last().unwrap();
    let request = CompletionRequest::new(last.as_ref().clone()).messages(prefix.iter().cloned());
    assert_eq!(request.chat_history.as_slice(), conversation.messages());
    assert!(matches!(
        request.chat_history.last().unwrap().as_ref(),
        Message::Assistant(_)
    ));
    request.validate_message_content().unwrap();
    println!("8. An ordered conversation can end in assistant without an empty user prompt.");
}
