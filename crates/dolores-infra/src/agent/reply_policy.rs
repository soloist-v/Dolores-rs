//! Product policy is separate from protocol termination and runtime settlement.
use dolores_core::agent::{
    AgentPolicy, ContextSnapshot, Failure, ModelDecision, ModelObservation, PolicyDecision,
};
use rig_core::message::{AssistantContent, Message};

pub enum ReplyPolicy {
    Visible,
    SilentAllowed,
}

impl AgentPolicy for ReplyPolicy {
    fn decide(&self, turn: &ModelObservation, _: &ContextSnapshot) -> PolicyDecision {
        if matches!(self, Self::Visible) && turn.decision() == &ModelDecision::Complete {
            let Message::Assistant(message) = &turn.message().message else {
                unreachable!("validated turn")
            };
            if !message.content.iter().any(
                |part| matches!(part, AssistantContent::Text(text) if !text.text.trim().is_empty()),
            ) {
                return PolicyDecision::Reject(Failure {
                    kind: "empty_reply".into(),
                    message: "The model ended its turn without a visible reply. Continue to request an answer.".into(),
                });
            }
        }
        PolicyDecision::Proceed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dolores_core::agent::RecordedMessage;
    use rig_core::message::{AssistantMessage, Reasoning, StopReason, Text};

    #[test]
    fn visible_reply_is_a_host_requirement_and_silent_completion_is_explicit() {
        let context = ContextSnapshot {
            agent_id: "agent".into(),
            run_id: "run".into(),
            step: 0,
            version: 0,
            input_watermark: 0,
            messages: vec![],
            provider_continuation: false,
        };
        for (parts, visible) in [
            (vec![], false),
            (vec![AssistantContent::Text(Text::new(" \n\t"))], false),
            (
                vec![AssistantContent::Reasoning(Reasoning::new("thinking"))],
                false,
            ),
            (vec![AssistantContent::Text(Text::new("Answer"))], true),
        ] {
            let mut message = AssistantMessage::new(parts);
            message.stop = Some(StopReason::Stop);
            let turn = ModelObservation::new(
                RecordedMessage::from(Message::Assistant(message)),
                ModelDecision::Complete,
            )
            .unwrap();
            assert_eq!(
                matches!(
                    ReplyPolicy::Visible.decide(&turn, &context),
                    PolicyDecision::Proceed
                ),
                visible
            );
            assert!(matches!(
                ReplyPolicy::SilentAllowed.decide(&turn, &context),
                PolicyDecision::Proceed
            ));
        }
    }
}
