//! Read the durable run verdict in the same snapshot as its messages.
use anyhow::Result;
use dolores_core::agent::{EndIntent, RunOutcome};
use serde::Serialize;
use sqlx::{Row, SqliteConnection};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationRun {
    pub run_id: String,
    /// None means the queued run has not finished settlement.
    pub resolution: Option<EndIntent>,
}

pub async fn latest_on(connection: &mut SqliteConnection) -> Result<Option<ConversationRun>> {
    let row =
        sqlx::query("SELECT run_id,outcome_hash FROM runs ORDER BY queued_commit_seq DESC LIMIT 1")
            .fetch_optional(&mut *connection)
            .await?;
    let Some(row) = row else { return Ok(None) };
    let resolution = if let Some(hash) = row.get::<Option<String>, _>("outcome_hash") {
        let outcome: RunOutcome = super::resources::json_on(connection, &hash).await?;
        Some(outcome.resolution())
    } else {
        None
    };
    Ok(Some(ConversationRun {
        run_id: row.get("run_id"),
        resolution,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        agent::journal::SqliteAgentJournal,
        storage::{SessionStore, conversation::ConversationData},
    };
    use dolores_core::agent::{
        ModelDecision, ModelObservation, RecordedMessage,
        journal::{AgentJournal, Fact},
    };
    use rig_core::message::{Message, StopReason};
    use serde_json::json;

    #[tokio::test]
    async fn timeline_verdict_and_final_answer_index_share_one_settlement_and_survive_reopen() {
        for mode in ["success", "cleanup", "unknown"] {
            let temp = tempfile::tempdir().unwrap();
            let store = SessionStore::open("run-test".into(), temp.path(), None)
                .await
                .unwrap();
            let journal = SqliteAgentJournal::new(store.clone(), None);
            journal.open(store.session_id()).await.unwrap();
            journal
                .commit(
                    "begin",
                    vec![
                        Fact::RunQueued {
                            run_id: "run".into(),
                        },
                        Fact::WorkPlanned {
                            run_id: "run".into(),
                            work_id: "model".into(),
                            step: 0,
                            kind: "model".into(),
                            input: json!({}),
                        },
                    ],
                )
                .await
                .unwrap();
            let queued = ConversationData::query_latest(store.read_pool(), 100)
                .await
                .unwrap();
            assert!(queued.run.unwrap().resolution.is_none());
            let mut message = Message::assistant("Answer");
            if let Message::Assistant(assistant) = &mut message {
                assistant.stop = Some(StopReason::Stop);
            }
            let mut record = RecordedMessage::from(message);
            record.metadata = json!({"runtime_work_id":"model"});
            let turn = ModelObservation::new(record, ModelDecision::Complete).unwrap();
            journal
                .commit(
                    "settle",
                    vec![
                        Fact::WorkSettled {
                            run_id: "run".into(),
                            work_id: "model".into(),
                            error: None,
                            observation: serde_json::to_value(&turn).unwrap(),
                        },
                        Fact::MessagesApplied {
                            run_id: "run".into(),
                            version: 1,
                            messages: vec![turn.into_message()],
                            reset: false,
                        },
                    ],
                )
                .await
                .unwrap();
            let outcome = RunOutcome {
            answer_message_ids: vec![],
                run_id: "run".into(),
                intent: EndIntent::Completed,
                final_answer: "Answer".into(),
                steps: 1,
                cleanup_errors: if mode == "cleanup" {
                    vec!["cleanup".into()]
                } else {
                    vec![]
                },
                unknown_effects: if mode == "unknown" {
                    vec!["external-work".into()]
                } else {
                    vec![]
                },
            };
            journal
                .commit(
                    "finish",
                    vec![Fact::RunFinished {
                        outcome: outcome.clone(),
                    }],
                )
                .await
                .unwrap();
            for reopen in [false, true] {
                if reopen {
                    journal.close().await.unwrap();
                }
                let reopened = if reopen {
                    Some(
                        SessionStore::open("run-test".into(), temp.path(), None)
                            .await
                            .unwrap(),
                    )
                } else {
                    None
                };
                let reading = reopened.as_ref().unwrap_or(&store);
                let page = ConversationData::query_latest(reading.read_pool(), 100)
                    .await
                    .unwrap();
                assert_eq!(page.run.unwrap().resolution, Some(outcome.resolution()));
                assert_eq!(
                    page.items
                        .iter()
                        .filter(|row| row.is_final_response)
                        .count(),
                    usize::from(mode == "success")
                );
                let entries = ConversationData::query_entries(reading.read_pool(), &[1])
                    .await
                    .unwrap();
                assert_eq!(entries.run.unwrap().resolution, Some(outcome.resolution()));
            }
        }
    }
}
