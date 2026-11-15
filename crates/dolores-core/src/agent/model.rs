//! A validated model turn. Its ordered SDK message is the only source of calls
//! and answer text; reasoning never becomes an execution instruction.
#[cfg(test)]
use super::ToolObservation;
use super::{RecordedMessage, Result, RuntimeError};
use rig_core::message::{AssistantContent, Message, StopReason, ToolCall};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelDecision {
    Complete,
    Tools,
    Continue,
    Limited(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(try_from = "ModelTurn")]
pub struct ModelObservation {
    message: RecordedMessage,
    decision: ModelDecision,
}

#[derive(Deserialize)]
struct ModelTurn {
    message: RecordedMessage,
    decision: ModelDecision,
}
impl TryFrom<ModelTurn> for ModelObservation {
    type Error = RuntimeError;
    fn try_from(turn: ModelTurn) -> Result<Self> {
        Self::new(turn.message, turn.decision)
    }
}

impl ModelObservation {
    pub fn new(mut message: RecordedMessage, decision: ModelDecision) -> Result<Self> {
        let Message::Assistant(assistant) = &message.message else {
            return Err(RuntimeError::new(
                "protocol",
                "model turn must be an assistant message",
            ));
        };
        let consistent = matches!(
            (&assistant.stop, &decision),
            (
                Some(StopReason::Stop),
                ModelDecision::Complete | ModelDecision::Continue
            ) | (Some(StopReason::ToolUse), ModelDecision::Tools)
                | (Some(StopReason::Length), ModelDecision::Limited(_))
        );
        if !consistent {
            return Err(RuntimeError::new(
                "protocol",
                format!(
                    "model stop {:?} contradicts turn decision {decision:?}",
                    assistant.stop
                ),
            ));
        }
        let calls = assistant.tool_calls().collect::<Vec<_>>();
        let mut ids = HashSet::new();
        for call in &calls {
            if !ids.insert(call.id.to_string()) {
                return Err(RuntimeError::new(
                    "protocol",
                    "model turn contains duplicate tool call identities",
                ));
            }
        }
        match &decision {
            ModelDecision::Tools if calls.is_empty() => {
                return Err(RuntimeError::new(
                    "protocol",
                    "tool turn contains no client calls",
                ));
            }
            ModelDecision::Complete | ModelDecision::Continue if !calls.is_empty() => {
                return Err(RuntimeError::new(
                    "protocol",
                    "model turn cannot finish or resume with unanswered client calls",
                ));
            }
            _ => {}
        }
        message.final_response = decision == ModelDecision::Complete;
        Ok(Self { message, decision })
    }
    pub fn message(&self) -> &RecordedMessage {
        &self.message
    }
    pub(super) fn stamp_work(&mut self, id: &str) {
        self.message.stamp_work(id);
    }
    pub fn decision(&self) -> &ModelDecision {
        &self.decision
    }
    pub fn calls(&self) -> impl Iterator<Item = &ToolCall> {
        match &self.message.message {
            Message::Assistant(assistant) => assistant.tool_calls(),
            _ => unreachable!("validated assistant turn"),
        }
    }
    pub fn call_occurrences(&self) -> impl Iterator<Item = (super::CallRef, &ToolCall)> {
        let Message::Assistant(assistant) = &self.message.message else {
            unreachable!("validated assistant turn")
        };
        assistant
            .content
            .iter()
            .enumerate()
            .filter_map(|(index, part)| {
                if let AssistantContent::ToolCall(call) = part {
                    Some((
                        super::CallRef {
                            message_id: self.message.id.clone(),
                            content_index: index,
                        },
                        call,
                    ))
                } else {
                    None
                }
            })
    }
    pub fn final_answer(&self) -> String {
        if self.decision != ModelDecision::Complete {
            return String::new();
        }
        let Message::Assistant(assistant) = &self.message.message else {
            unreachable!()
        };
        assistant
            .content
            .iter()
            .filter_map(|block| match block {
                AssistantContent::Text(text) => Some(text.text.as_str()),
                _ => None,
            })
            .collect()
    }
    pub fn into_message(self) -> RecordedMessage {
        self.message
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rig_core::message::UserContent;
    use rig_core::message::{AssistantMessage, Reasoning, Text, ToolFunction, ToolName};
    use serde_json::json;

    fn call() -> ToolCall {
        ToolCall::from_wire(
            "call-one",
            ToolFunction::new(ToolName::new("inspect").unwrap(), json!({})),
        )
    }
    fn message(blocks: Vec<AssistantContent>) -> RecordedMessage {
        let mut message = AssistantMessage::new(blocks);
        message.stop = Some(if message.tool_calls().next().is_some() {
            StopReason::ToolUse
        } else {
            StopReason::Stop
        });
        Message::Assistant(message).into()
    }
    #[test]
    fn model_turns_have_one_immutable_source_of_calls_answers_and_order() {
        for with_text in [false, true] {
            for calls in 0..=2 {
                for decision in [
                    ModelDecision::Complete,
                    ModelDecision::Continue,
                    ModelDecision::Tools,
                    ModelDecision::Limited("budget".into()),
                ] {
                    let mut blocks = vec![AssistantContent::Reasoning(Reasoning::new(
                        "fake_tool() is only text",
                    ))];
                    if with_text {
                        blocks.push(AssistantContent::Text(Text::new("answer")));
                    }
                    blocks.extend((0..calls).map(|index| {
                        AssistantContent::ToolCall(ToolCall::from_wire(
                            format!("call-{index}"),
                            call().function,
                        ))
                    }));
                    let mut original = message(blocks);
                    if matches!(decision, ModelDecision::Limited(_)) {
                        let Message::Assistant(message) = &mut original.message else {
                            unreachable!()
                        };
                        message.stop = Some(StopReason::Length);
                    }
                    let allowed = match decision {
                        ModelDecision::Tools => calls > 0,
                        ModelDecision::Complete | ModelDecision::Continue => calls == 0,
                        _ => true,
                    };
                    let turn = ModelObservation::new(original.clone(), decision.clone());
                    assert_eq!(turn.is_ok(), allowed);
                    if let Ok(turn) = turn {
                        assert_eq!(turn.calls().count(), calls);
                        assert_eq!(
                            serde_json::to_value(&turn.message().message).unwrap(),
                            serde_json::to_value(&original.message).unwrap()
                        );
                        assert_eq!(
                            turn.final_answer(),
                            if decision == ModelDecision::Complete && with_text {
                                "answer"
                            } else {
                                ""
                            }
                        );
                        let wire = serde_json::to_value(&turn).unwrap();
                        assert!(wire.get("calls").is_none() && wire.get("final_answer").is_none());
                        let restored: ModelObservation = serde_json::from_value(wire).unwrap();
                        assert_eq!(restored.calls().count(), calls);
                    }
                }
            }
        }
    }
    #[test]
    fn duplicate_calls_and_invalid_roles_cannot_enter_through_constructors_or_deserialization() {
        let duplicate = message(vec![
            AssistantContent::ToolCall(call()),
            AssistantContent::ToolCall(call()),
        ]);
        assert!(ModelObservation::new(duplicate.clone(), ModelDecision::Tools).is_err());
        assert!(
            serde_json::from_value::<ModelObservation>(
                json!({"message":duplicate,"decision":"Tools"})
            )
            .is_err()
        );
        assert!(
            ModelObservation::new(
                Message::user("not a model turn").into(),
                ModelDecision::Complete
            )
            .is_err()
        );
    }
    #[test]
    fn stop_and_decision_must_agree_in_constructors_and_deserialization() {
        for stop in [
            None,
            Some(StopReason::Stop),
            Some(StopReason::ToolUse),
            Some(StopReason::Length),
            Some(StopReason::Aborted("cut".into())),
            Some(StopReason::Error("bad".into())),
        ] {
            for decision in [
                ModelDecision::Complete,
                ModelDecision::Continue,
                ModelDecision::Tools,
                ModelDecision::Limited("budget".into()),
            ] {
                for has_call in [false, true] {
                    let mut record = message(if has_call {
                        vec![AssistantContent::ToolCall(call())]
                    } else {
                        vec![]
                    });
                    let Message::Assistant(assistant) = &mut record.message else {
                        unreachable!()
                    };
                    assistant.stop = stop.clone();
                    let allowed = match (&stop, &decision) {
                        (
                            Some(StopReason::Stop),
                            ModelDecision::Complete | ModelDecision::Continue,
                        ) => !has_call,
                        (Some(StopReason::ToolUse), ModelDecision::Tools) => has_call,
                        (Some(StopReason::Length), ModelDecision::Limited(_)) => true,
                        _ => false,
                    };
                    assert_eq!(
                        ModelObservation::new(record.clone(), decision.clone()).is_ok(),
                        allowed,
                        "{stop:?}, {decision:?}, call={has_call}"
                    );
                    assert_eq!(
                        serde_json::from_value::<ModelObservation>(
                            json!({"message": record,"decision":decision})
                        )
                        .is_ok(),
                        allowed
                    );
                }
            }
        }
    }

    #[test]
    fn tool_results_must_match_the_invocation_exactly_once() {
        let expected = call();
        let result = Message::User {
            content: vec![UserContent::ToolResult(expected.result(vec![]))],
        };
        for count in [0, 1, 2] {
            let observation = ToolObservation {
                messages: vec![result.clone().into(); count],
                new_context: None,
                unknown_effects: vec![],
            };
            assert_eq!(observation.validate_for(&expected).is_ok(), count == 1);
        }
        let other = ToolCall::from_wire("other", expected.function.clone());
        let observation = ToolObservation {
            messages: vec![
                Message::User {
                    content: vec![UserContent::ToolResult(other.result(vec![]))],
                }
                .into(),
            ],
            new_context: None,
            unknown_effects: vec![],
        };
        assert!(observation.validate_for(&expected).is_err());
    }
}
