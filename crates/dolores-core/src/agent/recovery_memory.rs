use crate::agent::recent_assistant_signals::{AssistantSignal, RecentAssistantSignals};
use crate::agent::recent_user_inputs::RecentUserInputs;
use rig_core::OneOrMany;
use rig_core::message::Message;

#[derive(Debug, Default, Clone)]
pub(crate) struct RecoveryMemory {
    user_inputs: RecentUserInputs,
    assistant_signals: RecentAssistantSignals,
}

impl RecoveryMemory {
    pub(crate) fn record_user_input(&mut self, input: String) {
        self.user_inputs.push(input);
    }

    pub(crate) fn record_final_answer(&mut self, answer: &str) {
        self.assistant_signals.set_final_answer(answer);
    }

    pub(crate) fn record_assistant_history(&mut self, history: &OneOrMany<Message>) {
        self.assistant_signals.extend_from_history(history);
    }

    pub(crate) fn user_inputs(&self) -> Vec<String> {
        self.user_inputs.entries()
    }

    pub(crate) fn final_answer(&self) -> Option<&str> {
        self.assistant_signals.final_answer()
    }

    pub(crate) fn assistant_progress(&self) -> Vec<AssistantSignal> {
        self.assistant_signals.progress()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rig_core::message::{AssistantContent, Reasoning, Text};

    #[test]
    fn stores_user_input_final_answer_and_assistant_progress() {
        let history = OneOrMany::many(vec![
            Message::system("system"),
            Message::Assistant {
                id: None,
                content: OneOrMany::many(vec![
                    AssistantContent::Reasoning(Reasoning::new("thinking")),
                    AssistantContent::Text(Text {
                        text: "visible".to_string(),
                        additional_params: None,
                    }),
                ])
                .unwrap(),
            },
        ])
        .unwrap();
        let mut memory = RecoveryMemory::default();

        memory.record_user_input("latest request".to_string());
        memory.record_final_answer("done");
        memory.record_assistant_history(&history);

        assert_eq!(memory.user_inputs(), vec!["latest request".to_string()]);
        assert_eq!(memory.final_answer(), Some("done"));
        assert_eq!(
            memory.assistant_progress(),
            vec![AssistantSignal {
                text: "visible".to_string(),
                reasoning: "thinking".to_string(),
            }]
        );
    }
}
