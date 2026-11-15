//! A stop intent records why scheduling stopped. Resolution also accounts for
//! settlement; every consumer uses this verdict rather than interpreting intent.
use super::{EndIntent, Failure, RunOutcome};

impl RunOutcome {
    pub fn resolution(&self) -> EndIntent {
        if matches!(self.intent, EndIntent::Failed(_)) {
            return self.intent.clone();
        }
        if !self.unknown_effects.is_empty() {
            return EndIntent::Failed(Failure {
                kind: "external_outcome_unknown".into(),
                message: format!(
                    "external work remains unconfirmed: {}",
                    self.unknown_effects.join(", ")
                ),
            });
        }
        if !self.cleanup_errors.is_empty() {
            return EndIntent::Failed(Failure {
                kind: "cleanup_failed".into(),
                message: format!("run cleanup failed: {}", self.cleanup_errors.join("; ")),
            });
        }
        self.intent.clone()
    }

    pub fn is_completed(&self) -> bool {
        matches!(self.resolution(), EndIntent::Completed)
    }
}

impl EndIntent {
    /// Stable product status, shared by live events and durable projections.
    pub fn status(&self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Interrupted(_) => "interrupted",
            Self::Limited(_) => "limited",
            Self::Failed(_) => "failed",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::StopReason;

    #[test]
    fn resolution_preserves_intent_but_never_reports_unsettled_work_as_success() {
        for intent in [
            EndIntent::Completed,
            EndIntent::Interrupted(StopReason::User),
            EndIntent::Limited("budget".into()),
            EndIntent::Failed("original".into()),
        ] {
            for cleanup in [false, true] {
                for unknown in [false, true] {
                    let outcome = RunOutcome {
            answer_message_ids: vec![],
                        run_id: "run".into(),
                        intent: intent.clone(),
                        final_answer: "answer".into(),
                        steps: 1,
                        cleanup_errors: if cleanup {
                            vec!["cleanup".into()]
                        } else {
                            vec![]
                        },
                        unknown_effects: if unknown { vec!["work".into()] } else { vec![] },
                    };
                    assert_eq!(
                        outcome.is_completed(),
                        intent == EndIntent::Completed && !cleanup && !unknown
                    );
                    if cleanup || unknown || matches!(intent, EndIntent::Failed(_)) {
                        assert!(matches!(outcome.resolution(), EndIntent::Failed(_)));
                    } else {
                        assert_eq!(outcome.resolution(), intent);
                    }
                    assert_eq!(outcome.intent, intent);
                }
            }
        }
    }
}
