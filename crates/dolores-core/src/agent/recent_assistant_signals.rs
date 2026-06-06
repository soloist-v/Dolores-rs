use rig_core::OneOrMany;
use rig_core::message::{AssistantContent, Message, Text};
use std::collections::VecDeque;

const MAX_RECENT_ASSISTANT_SIGNALS: usize = 5;
const MAX_ASSISTANT_SIGNAL_CHARS: usize = 2_000;

#[derive(Debug, Default, Clone)]
pub(crate) struct RecentAssistantSignals {
    final_answer: Option<String>,
    progress: VecDeque<AssistantSignal>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AssistantSignal {
    pub(crate) text: String,
    pub(crate) reasoning: String,
}

impl RecentAssistantSignals {
    pub(crate) fn set_final_answer(&mut self, answer: &str) {
        let answer = answer.trim();
        if !answer.is_empty() {
            self.final_answer = Some(answer.to_string());
        }
    }

    pub(crate) fn extend_from_history(&mut self, history: &OneOrMany<Message>) {
        let messages = history.iter().collect::<Vec<_>>();
        let mut signals = messages
            .into_iter()
            .rev()
            .filter_map(assistant_signal_from_message)
            .take(MAX_RECENT_ASSISTANT_SIGNALS)
            .collect::<Vec<_>>();
        signals.reverse();
        for signal in signals {
            self.push_progress(signal);
        }
    }

    pub(crate) fn final_answer(&self) -> Option<&str> {
        self.final_answer.as_deref()
    }

    pub(crate) fn progress(&self) -> Vec<AssistantSignal> {
        self.progress.iter().cloned().collect()
    }

    fn push_progress(&mut self, signal: AssistantSignal) {
        if signal.text.is_empty() && signal.reasoning.is_empty() {
            return;
        }
        if self.progress.back().is_some_and(|last| last == &signal) {
            return;
        }
        self.progress.push_back(signal);
        while self.progress.len() > MAX_RECENT_ASSISTANT_SIGNALS {
            self.progress.pop_front();
        }
    }
}

fn assistant_signal_from_message(message: &Message) -> Option<AssistantSignal> {
    let Message::Assistant { content, .. } = message else {
        return None;
    };
    let mut text = String::new();
    let mut reasoning = String::new();
    for item in content.iter() {
        match item {
            AssistantContent::Text(Text { text: value }) => text.push_str(value),
            AssistantContent::Reasoning(reasoning_block) => {
                let value = reasoning_block.display_text();
                if !value.is_empty() {
                    if !reasoning.is_empty() {
                        reasoning.push('\n');
                    }
                    reasoning.push_str(&value);
                }
            }
            _ => {}
        }
    }

    let text = truncate_signal_text(&text);
    let reasoning = truncate_signal_text(&reasoning);
    (!text.is_empty() || !reasoning.is_empty()).then_some(AssistantSignal { text, reasoning })
}

fn truncate_signal_text(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() <= MAX_ASSISTANT_SIGNAL_CHARS {
        return text.to_string();
    }

    let mut end = 0;
    for (count, (index, ch)) in text.char_indices().enumerate() {
        if count >= MAX_ASSISTANT_SIGNAL_CHARS.saturating_sub(3) {
            break;
        }
        end = index + ch.len_utf8();
    }
    format!("{}...", text[..end].trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rig_core::message::Reasoning;

    #[test]
    fn keeps_single_final_answer() {
        let mut signals = RecentAssistantSignals::default();
        signals.set_final_answer(" first ");
        signals.set_final_answer(" second ");

        assert_eq!(signals.final_answer(), Some("second"));
    }

    #[test]
    fn extracts_recent_assistant_text_and_reasoning_from_history() {
        let history = OneOrMany::many(vec![
            Message::system("system"),
            Message::user("user"),
            Message::Assistant {
                id: None,
                content: OneOrMany::many(vec![
                    AssistantContent::Reasoning(Reasoning::new("thinking")),
                    AssistantContent::Text(Text {
                        text: "visible".to_string(),
                    }),
                ])
                .unwrap(),
            },
        ])
        .unwrap();
        let mut signals = RecentAssistantSignals::default();

        signals.extend_from_history(&history);

        assert_eq!(
            signals.progress(),
            vec![AssistantSignal {
                text: "visible".to_string(),
                reasoning: "thinking".to_string(),
            }]
        );
    }
}
