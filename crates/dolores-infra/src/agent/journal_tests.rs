use super::journal::SqliteAgentJournal;
use crate::{database::model::ConversationData, storage::SessionStore};
use dolores_core::agent::{journal::*, *};
use rig_core::message::{DocumentSourceKind, Image, Message, UserContent};
use serde_json::json;

async fn session() -> (tempfile::TempDir, SessionStore) {
    let temp = tempfile::tempdir().unwrap();
    let session = SessionStore::open("journal-test".into(), temp.path(), None)
        .await
        .unwrap();
    (temp, session)
}
fn accepted(run: &str, text: &str) -> Fact {
    let submission = InputSubmission::new(vec![UserContent::text(text)]);
    Fact::InputAccepted {
        source: None,
receipt: InputReceipt {
            origin: Default::default(), effect: Default::default(),
            input_id: new_id(),
            run_id: run.into(),
            command_key: submission.command_key.clone(),
            fingerprint: submission.fingerprint(),
            sequence: 0,
        },
        message: Message::User {
            content: submission.content,
        },
    }
}

#[tokio::test]
async fn recovery_adopts_answer_proposals_only_after_policy_acceptance() {
    use rig_core::message::{
        AssistantContent, AssistantMessage, Reasoning, StopReason as ModelStop,
    };
    for policy in [
        None,
        Some(PolicyDecision::Reject(Failure {
            kind: "empty_reply".into(),
            message: "No answer".into(),
        })),
        Some(PolicyDecision::Proceed),
    ] {
        let (_temp, session) = session().await;
        let journal = SqliteAgentJournal::new(session.clone(), None);
        journal.open(session.session_id()).await.unwrap();
        journal
            .commit(
                "begin",
                vec![
                    Fact::RunQueued {
                        run_id: "run".into(),
                    },
                    Fact::MessagesApplied {
                        run_id: "run".into(),
                        version: 1,
                        messages: vec![
                            Message::system("rules").into(),
                            Message::user("Answer").into(),
                        ],
                        reset: true,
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
        let mut assistant = AssistantMessage::new(vec![AssistantContent::Reasoning(
            Reasoning::new("Only thinking"),
        )]);
        assistant.stop = Some(ModelStop::Stop);
        let mut record = RecordedMessage::from(Message::Assistant(assistant));
        record.metadata = json!({"runtime_work_id":"model"});
        let id = record.id.clone();
        let turn = ModelObservation::new(record, ModelDecision::Complete).unwrap();
        journal
            .commit(
                "model",
                vec![
                    Fact::WorkSettled {
                        run_id: "run".into(),
                        work_id: "model".into(),
                        error: None,
                        observation: serde_json::to_value(turn).unwrap(),
                    },
                    Fact::WorkPlanned {
                        run_id: "run".into(),
                        work_id: "policy".into(),
                        step: 0,
                        kind: "policy".into(),
                        input: json!({"proposal_message":id}),
                    },
                ],
            )
            .await
            .unwrap();
        if let Some(decision) = &policy {
            journal
                .commit(
                    "policy",
                    vec![Fact::WorkSettled {
                        run_id: "run".into(),
                        work_id: "policy".into(),
                        error: None,
                        observation: serde_json::to_value(decision).unwrap(),
                    }],
                )
                .await
                .unwrap();
        }
        journal.close().await.unwrap();
        let reopened = SqliteAgentJournal::new(session.clone(), None);
        let context = reopened.open(session.session_id()).await.unwrap();
        assert_eq!(
            context.messages.iter().any(|message| message.id == id),
            matches!(policy, Some(PolicyDecision::Proceed))
        );
        let history = ConversationData::query_latest(session.read_pool(), 100)
            .await
            .unwrap();
        assert!(
            history.items.iter().any(|message| message.message_id == id),
            "proposal evidence must remain in the transcript"
        );
        assert!(
            !history
                .items
                .iter()
                .any(|message| message.is_final_response)
        );
        reopened.close().await.unwrap();
    }
}

#[tokio::test]
async fn durable_receipt_and_timeline_share_one_transaction_and_adoption_never_duplicates() {
    let (_temp, session) = session().await;
    let journal = SqliteAgentJournal::new(session.clone(), None);
    journal.open(session.session_id()).await.unwrap();
    let fact = accepted("run-1", "hello");
    let receipt = journal
        .commit(
            "input-key",
            vec![
                Fact::RunQueued {
                    run_id: "run-1".into(),
                },
                fact.clone(),
            ],
        )
        .await
        .unwrap();
    let original = journal.resolve("input-key").await.unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(&receipt).unwrap(),
        serde_json::to_value(&original).unwrap()
    );
    let Fact::InputAccepted {
        source: None,
receipt: input,
        message,
    } = receipt.facts[1].clone()
    else {
        panic!()
    };
    journal
        .commit(
            "input-key",
            vec![
                Fact::RunQueued {
                    run_id: "run-1".into(),
                },
                fact,
            ],
        )
        .await
        .unwrap();
    assert_eq!(
        journal.commit("input-key", vec![]).await.unwrap_err().kind,
        "command_conflict"
    );
    let mut record = RecordedMessage::from(message);
    record.id = input.input_id.clone();
    record.metadata = json!({"runtime_input_id":input.input_id});
    journal
        .commit(
            "apply",
            vec![
                Fact::InputsApplied {
                    run_id: "run-1".into(),
                    inputs: vec![input.input_id],
                    version: 1,
                },
                Fact::MessagesApplied {
                    run_id: "run-1".into(),
                    version: 1,
                    messages: vec![record],
                    reset: false,
                },
            ],
        )
        .await
        .unwrap();
    let rows = ConversationData::get_epoch(session.conversation_pool(), None)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].ext_data.as_ref().unwrap()["runtime_input_status"],
        "applied"
    );
    journal.close().await.unwrap();
}

#[tokio::test]
async fn projection_failure_rolls_back_receipt_message_and_media_together() {
    let (_temp, session) = session().await;
    let journal = SqliteAgentJournal::new(session.clone(), None);
    journal.open(session.session_id()).await.unwrap();
    // Force the final projection to fail after the message/media insert ran.
    sqlx::query("CREATE TRIGGER reject_input BEFORE INSERT ON inputs BEGIN SELECT RAISE(ABORT,'injected projection failure'); END").execute(session.conversation_pool()).await.unwrap();
    let mut fact = accepted("run-1", "hello");
    if let Fact::InputAccepted { message, .. } = &mut fact {
        *message = Message::User {
            content: vec![UserContent::Image(Image {
                data: DocumentSourceKind::Base64("aGVsbG8=".into()),
                media_type: None,
                detail: None,
                native: None,
            })],
        };
    }
    assert!(journal.commit("failed", vec![fact]).await.is_err());
    assert!(journal.resolve("failed").await.unwrap().is_none());
    for table in [
        "messages",
        "message_file_refs",
        "files",
        "inputs",
        "commits",
        "outbox",
    ] {
        let count: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
                .fetch_one(session.conversation_pool())
                .await
                .unwrap();
        assert_eq!(count, 0, "{table}");
    }
    journal.close().await.unwrap();
}

#[tokio::test]
async fn journal_ownership_is_exclusive_and_process_lost_inputs_are_not_applied() {
    let (_temp, session) = session().await;
    let journal = SqliteAgentJournal::new(session.clone(), None);
    journal.open(session.session_id()).await.unwrap();
    let contender = SqliteAgentJournal::new(session.clone(), None);
    assert_eq!(
        contender.open(session.session_id()).await.unwrap_err().kind,
        "ownership"
    );
    journal
        .commit(
            "run",
            vec![
                Fact::RunQueued {
                    run_id: "old-run".into(),
                },
                accepted("old-run", "unadopted"),
                Fact::WorkPlanned {
                    run_id: "old-run".into(),
                    work_id: "uncertain-work".into(),
                    step: 0,
                    kind: "tool".into(),
                    input: json!({}),
                },
            ],
        )
        .await
        .unwrap();
    journal.close().await.unwrap();
    let restored = contender.open(session.session_id()).await.unwrap();
    assert!(restored.messages.is_empty());
    let recovered = contender
        .resolve(&format!("recover:{}", restored.sequence))
        .await
        .unwrap()
        .unwrap();
    assert!(
        recovered
            .facts
            .iter()
            .any(|f| matches!(f, Fact::InputsNotApplied { reason, .. } if reason=="process_lost"))
    );
    assert!(recovered.facts.iter().any(|f| matches!(f, Fact::RunFinished { outcome } if outcome.intent==EndIntent::Interrupted(StopReason::ProcessLost) && outcome.unknown_effects.contains(&"uncertain-work".to_string()))));
    contender.close().await.unwrap();
}

#[tokio::test]
async fn durable_end_intent_survives_process_loss_without_becoming_a_user_stop() {
    let (_temp, session) = session().await;
    let journal = SqliteAgentJournal::new(session.clone(), None);
    journal.open(session.session_id()).await.unwrap();
    let receipt = journal
        .commit(
            "intent",
            vec![
                Fact::RunQueued {
                    run_id: "run".into(),
                },
                Fact::StopRecorded {
                    run_id: "run".into(),
                    intent: EndIntent::Completed,
                },
            ],
        )
        .await
        .unwrap();
    journal.close().await.unwrap();
    let reopened = SqliteAgentJournal::new(session.clone(), None);
    reopened.open(session.session_id()).await.unwrap();
    let recovery = reopened
        .resolve(&format!("recover:{}", receipt.sequence))
        .await
        .unwrap()
        .unwrap();
    assert!(recovery.facts.iter().any(
        |f| matches!(f, Fact::RunFinished { outcome } if outcome.intent==EndIntent::Completed)
    ));
    reopened.close().await.unwrap();
}

#[tokio::test]
async fn truncating_timeline_also_replaces_durable_context_before_reopening() {
    let (_temp, session) = session().await;
    let journal = SqliteAgentJournal::new(session.clone(), None);
    journal.open(session.session_id()).await.unwrap();
    journal
        .commit(
            "messages",
            vec![Fact::MessagesApplied {
                run_id: "run".into(),
                version: 1,
                messages: vec![Message::user("keep").into()],
                reset: false,
            }],
        )
        .await
        .unwrap();
    journal
        .commit(
            "anchor",
            vec![Fact::MessagesApplied {
                run_id: "run".into(),
                version: 2,
                messages: vec![
                    Message::user("redo").into(),
                    Message::assistant("remove").into(),
                ],
                reset: false,
            }],
        )
        .await
        .unwrap();
    journal.close().await.unwrap();
    let rows = ConversationData::get_epoch(session.conversation_pool(), None)
        .await
        .unwrap();
    let boundary = rows[1].id;
    let remaining =
        SqliteAgentJournal::truncate(session.clone(), boundary, Some(0), Some("edit".into()))
            .await
            .unwrap();
    assert_eq!(remaining.len(), 1);
    let reopened = SqliteAgentJournal::new(session.clone(), None);
    let restored = reopened.open(session.session_id()).await.unwrap();
    let json = serde_json::to_string(&restored.messages).unwrap();
    assert!(json.contains("keep"));
    assert!(!json.contains("remove"));
    reopened.close().await.unwrap();
}

#[tokio::test]
async fn recovery_applies_an_already_settled_tool_result_without_reexecuting_or_duplicating_it() {
    use rig_core::message::{
        AssistantContent, AssistantMessage, Text, ToolCall, ToolFunction, ToolName, ToolResult,
        ToolResultContent,
    };
    let (_temp, session) = session().await;
    let journal = SqliteAgentJournal::new(session.clone(), None);
    journal.open(session.session_id()).await.unwrap();
    let call = ToolCall::from_wire(
        "call_1",
        ToolFunction::new(ToolName::new("fixture").unwrap(), json!({})),
    );
    let assistant = Message::Assistant(AssistantMessage::new(vec![AssistantContent::ToolCall(
        call.clone(),
    )]));
    journal
        .commit(
            "before-tool",
            vec![
                Fact::RunQueued {
                    run_id: "run".into(),
                },
                Fact::MessagesApplied {
                    run_id: "run".into(),
                    version: 1,
                    messages: vec![Message::user("execute").into(), assistant.into()],
                    reset: false,
                },
                Fact::WorkPlanned {
                    run_id: "run".into(),
                    work_id: "tool-work".into(),
                    step: 0,
                    kind: "tool".into(),
                    input: json!({}),
                },
            ],
        )
        .await
        .unwrap();
    let mut result = RecordedMessage::from(Message::User {
        content: vec![UserContent::ToolResult(ToolResult {
            call: call.id,
            name: call.function.name,
            content: vec![ToolResultContent::Text(Text::new("actual result"))],
            is_error: false,
        })],
    });
    result.metadata = json!({"runtime_work_id":"tool-work"});
    let actual = ToolObservation {
        messages: vec![result],
        new_context: None,
        unknown_effects: vec![],
    };
    journal
        .commit(
            "settled-before-context-apply",
            vec![Fact::WorkSettled {
                run_id: "run".into(),
                work_id: "tool-work".into(),
                error: None,
                observation: serde_json::to_value(actual).unwrap(),
            }],
        )
        .await
        .unwrap();
    journal.close().await.unwrap();
    for _ in 0..2 {
        let reopened = SqliteAgentJournal::new(session.clone(), None);
        let restored = reopened.open(session.session_id()).await.unwrap();
        assert!(
            serde_json::to_string(&restored.messages)
                .unwrap()
                .contains("actual result")
        );
        let rows = ConversationData::get_epoch(session.conversation_pool(), None)
            .await
            .unwrap();
        assert_eq!(
            rows.len(),
            3,
            "the settled result must be projected only once"
        );
        reopened.close().await.unwrap();
    }
}

#[tokio::test]
async fn steering_atomically_supersedes_questions_and_a_closed_writer_cannot_commit() {
    use crate::database::model::{AgentInputRequestData, AgentInputRequestStatus, Table};
    let (_temp, session) = session().await;
    let journal = SqliteAgentJournal::new(session.clone(), None);
    journal.open(session.session_id()).await.unwrap();
    let mut question =
        AgentInputRequestData::new(session.session_id(), "run", "question-call", vec![], None);
    question.invocation_id = "question-work".into();
    question.upsert(session.conversation_pool()).await.unwrap();
    journal
        .commit(
            "input:steer",
            vec![accepted("run", "normal message supersedes the form")],
        )
        .await
        .unwrap();
    let row = AgentInputRequestData::find_optional(session.conversation_pool(), &question.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.status, AgentInputRequestStatus::Canceled);
    assert!(
        !AgentInputRequestData::transition_pending(
            session.conversation_pool(),
            &question.id,
            AgentInputRequestStatus::Answered,
            Some(&json!({}))
        )
        .await
        .unwrap()
    );
    journal.close().await.unwrap();
    assert_eq!(
        journal
            .commit("stale-writer", vec![])
            .await
            .unwrap_err()
            .kind,
        "ownership"
    );
}

#[tokio::test]
async fn a_missing_global_projection_rebuilds_from_local_commits_without_external_work() {
    let (_temp, session) = session().await;
    let global = crate::database::crud::open_sqlite_pool(&_temp.path().join("global.db"))
        .await
        .unwrap();
    crate::database::model::create_data_home_schema(&global)
        .await
        .unwrap();
    use crate::database::model::{
        AgentKind, DEFAULT_PROJECT_ID, SessionData, SessionStatus, Table, WorkspaceKind,
    };
    let now = chrono::Utc::now();
    SessionData {
        id: session.session_id().into(),
        name: "test".into(),
        agent_kind: AgentKind::Main,
        parent_id: None,
        current_model_id: None,
        project_id: DEFAULT_PROJECT_ID.into(),
        workspace_path: String::new(),
        workspace_kind: WorkspaceKind::Managed,
        session_dir: session.root().to_string_lossy().into_owned(),
        status: SessionStatus::Ready,
        extra_data: Default::default(),
        conversation_path: session.conversation_db().to_string_lossy().into_owned(),
        latest_usage_json: None,
        created_at: now,
        updated_at: now,
    }
    .upsert(&global)
    .await
    .unwrap();
    let journal = SqliteAgentJournal::new(session.clone(), None);
    journal.open(session.session_id()).await.unwrap();
    journal
        .commit(
            "seed",
            vec![Fact::MessagesApplied {
                run_id: String::new(),
                version: 1,
                messages: vec![Message::system("rules").into()],
                reset: true,
            }],
        )
        .await
        .unwrap();
    journal.close().await.unwrap();
    SqliteAgentJournal::reconcile_projection(&session, &global)
        .await
        .unwrap();
    sqlx::query("DELETE FROM conversation_projection")
        .execute(&global)
        .await
        .unwrap();
    SqliteAgentJournal::reconcile_projection(&session, &global)
        .await
        .unwrap();
    let water: i64 = sqlx::query_scalar("SELECT commit_seq FROM conversation_projection")
        .fetch_one(&global)
        .await
        .unwrap();
    assert_eq!(water, 1);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM messages")
            .fetch_one(session.read_pool())
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn recovery_never_synthesizes_executions_or_feedback_for_rejected_calls() {
    use rig_core::message::{
        AssistantContent, AssistantMessage, StopReason as ModelStop, ToolCall, ToolFunction,
        ToolName,
    };
    let (_temp, session) = session().await;
    let journal = SqliteAgentJournal::new(session.clone(), None);
    journal.open(session.session_id()).await.unwrap();
    let call = ToolCall::from_wire(
        "duplicate",
        ToolFunction::new(ToolName::new("inspect").unwrap(), json!({})),
    );
    let mut assistant = AssistantMessage::new(vec![
        AssistantContent::ToolCall(call.clone()),
        AssistantContent::ToolCall(call),
    ]);
    assistant.stop = Some(ModelStop::Aborted("invalid response".into()));
    let mut record = RecordedMessage::from(Message::Assistant(assistant));
    record.metadata = json!({"runtime_work_id":"model","protocol":{"invalid":true}});
    let mut error = RuntimeError::new("protocol", "duplicate call identity");
    error.observations.push(record);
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
                Fact::WorkSettled {
                    run_id: "run".into(),
                    work_id: "model".into(),
                    error: Some("protocol".into()),
                    observation: serde_json::to_value(error).unwrap(),
                },
            ],
        )
        .await
        .unwrap();
    journal.close().await.unwrap();
    let reopened = SqliteAgentJournal::new(session.clone(), None);
    let restored = reopened.open(session.session_id()).await.unwrap();
    assert_eq!(restored.messages.len(), 1);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM tool_result_index")
            .fetch_one(session.read_pool())
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM messages WHERE integrity='rejected'")
            .fetch_one(session.read_pool())
            .await
            .unwrap(),
        1
    );
    reopened.close().await.unwrap();
}
