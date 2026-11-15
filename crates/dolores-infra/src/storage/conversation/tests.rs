use super::*;
use crate::storage::SessionStore;
use dolores_core::agent::{RecordedMessage, journal::AgentJournal};
use rig_core::message::{
    AssistantContent, AssistantMessage, Message, ToolCall, ToolFunction, ToolName,
    ToolResultContent, UserContent,
};
use serde_json::json;

async fn session() -> (tempfile::TempDir, SessionStore) {
    let temp = tempfile::tempdir().unwrap();
    let store = SessionStore::open("conversation-test".into(), temp.path(), None)
        .await
        .unwrap();
    (temp, store)
}
#[tokio::test]
async fn messages_are_append_only_and_mixed_blocks_and_opaque_arguments_roundtrip() {
    let (_temp, store) = session().await;
    let call = ToolCall::from_wire(
        "same-wire",
        ToolFunction::new(
            ToolName::new("inspect").unwrap(),
            json!({"data":{"type":"raw","value":[1,2,3]}}),
        ),
    );
    let message = Message::Assistant(AssistantMessage::new(vec![
        AssistantContent::Reasoning(rig_core::message::Reasoning::new("first")),
        AssistantContent::Text(rig_core::message::Text::new("then")),
        AssistantContent::ToolCall(call),
    ]));
    let row = ConversationData::from_message(
        chrono::Utc::now(),
        0,
        "run",
        message.clone(),
        None,
        false,
        None,
    );
    let seq = row.append_import(store.conversation_pool()).await.unwrap();
    let loaded = ConversationData::find_by_id(store.read_pool(), &seq)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(&loaded.message).unwrap(),
        serde_json::to_value(message).unwrap()
    );
    assert!(
        sqlx::query("UPDATE messages SET content_json='{}' WHERE seq=?")
            .bind(seq)
            .execute(store.conversation_pool())
            .await
            .is_err()
    );
    assert!(
        sqlx::query("DELETE FROM messages WHERE seq=?")
            .bind(seq)
            .execute(store.conversation_pool())
            .await
            .is_err()
    );
    let columns: Vec<String> = sqlx::query("PRAGMA table_info(messages)")
        .fetch_all(store.read_pool())
        .await
        .unwrap()
        .iter()
        .map(|row| {
            use sqlx::Row;
            row.get("name")
        })
        .collect();
    assert!(!columns.iter().any(|name| matches!(
        name.as_str(),
        "ext_data" | "user_content_type" | "assistant_content_type" | "is_final_response"
    )));
}
#[tokio::test]
async fn current_epoch_is_authoritative_even_when_empty_and_old_epoch_receives_late_records() {
    let (_temp, store) = session().await;
    let old = ConversationData::from_message(
        chrono::Utc::now(),
        0,
        "run",
        Message::user("old"),
        None,
        false,
        None,
    );
    old.append_import(store.conversation_pool()).await.unwrap();
    let mut tx = store.conversation_pool().begin().await.unwrap();
    schema::ensure_epoch(&mut tx, 1, "handoff").await.unwrap();
    sqlx::query("UPDATE session_meta SET current_epoch=1 WHERE singleton=1")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(
        ConversationData::get_epoch(store.read_pool(), None)
            .await
            .unwrap()
            .is_empty()
    );
    let late = ConversationData::from_message(
        chrono::Utc::now(),
        0,
        "run",
        Message::user("late old observation"),
        None,
        false,
        None,
    );
    late.append_import(store.conversation_pool()).await.unwrap();
    assert!(
        ConversationData::get_epoch(store.read_pool(), None)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        ConversationData::get_epoch(store.read_pool(), Some(0))
            .await
            .unwrap()
            .len(),
        2
    );
}
#[tokio::test]
async fn journal_stores_references_and_reopens_the_same_context_without_copying_messages() {
    use dolores_core::agent::journal::Fact;
    let (_temp, store) = session().await;
    let journal = crate::agent::journal::SqliteAgentJournal::new(store.clone(), None);
    journal.open(store.session_id()).await.unwrap();
    let record = RecordedMessage::from(Message::system("instructions"));
    journal
        .commit(
            "seed",
            vec![Fact::MessagesApplied {
                run_id: String::new(),
                version: 1,
                messages: vec![record.clone()],
                reset: true,
            }],
        )
        .await
        .unwrap();
    let receipt = journal.resolve("seed").await.unwrap().unwrap();
    assert!(
        matches!(&receipt.facts[0],Fact::MessagesApplied{messages,..} if messages[0].id==record.id)
    );
    let encoded: String =
        sqlx::query_scalar("SELECT facts_json FROM commits WHERE command_key='seed'")
            .fetch_one(store.read_pool())
            .await
            .unwrap();
    assert!(!encoded.contains("instructions"));
    assert!(encoded.contains("$message"));
    journal.close().await.unwrap();
    let next = crate::agent::journal::SqliteAgentJournal::new(store.clone(), None);
    let restored = next.open(store.session_id()).await.unwrap();
    assert_eq!(restored.messages.len(), 1);
    assert_eq!(restored.messages[0].id, record.id);
    next.close().await.unwrap();
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages")
        .fetch_one(store.read_pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
}
#[tokio::test]
async fn call_occurrences_correlate_results_without_wire_id_guessing() {
    let (_temp, store) = session().await;
    for n in 0..2 {
        let call = ToolCall::from_wire(
            "reused",
            ToolFunction::new(ToolName::new("inspect").unwrap(), json!({"n":n})),
        );
        let assistant = ConversationData::from_message(
            chrono::Utc::now(),
            0,
            "run",
            Message::Assistant(AssistantMessage::new(vec![AssistantContent::ToolCall(
                call.clone(),
            )])),
            None,
            false,
            None,
        );
        let seq = assistant
            .append_import(store.conversation_pool())
            .await
            .unwrap();
        let result = ConversationData::from_message(
            chrono::Utc::now(),
            0,
            "run",
            Message::User {
                content: vec![UserContent::ToolResult(
                    call.result(vec![ToolResultContent::text(format!("result-{n}"))]),
                )],
            },
            None,
            false,
            Some(json!({"call_ref":{"message_id":assistant.message_id,"content_index":0}})),
        );
        result
            .append_import(store.conversation_pool())
            .await
            .unwrap();
        let found = ConversationData::find_tool_result(store.read_pool(), seq, "reused")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.message_id, result.message_id);
    }
}
#[tokio::test]
async fn tool_icon_updates_keep_historical_snapshot_and_resources_stable() {
    use crate::tools::{ToolIcon, ToolOrigin, ToolSchema};
    use snapshots::ToolBinding;
    let (_temp, store) = session().await;
    let binding = |letter: &str| ToolBinding {
        wire_name: "inspect".into(),
        origin: ToolOrigin::BuiltIn {
            tool_name: "inspect".into(),
        },
        schema: ToolSchema {
            name: "inspect".into(),
            description: "inspect".into(),
            parameters: json!({"type":"object"}),
            strict: None,
        },
        emoji: letter.into(),
        icons: vec![ToolIcon {
            src: format!("data:image/svg+xml,<svg>{letter}</svg>"),
            mime_type: Some("image/svg+xml".into()),
            sizes: None,
            theme: None,
        }],
        execution_site: "client".into(),
    };
    snapshots::freeze(store.conversation_pool(), "request-a", vec![binding("A")])
        .await
        .unwrap();
    let call = ToolCall::from_wire(
        "call",
        ToolFunction::new(ToolName::new("inspect").unwrap(), json!({})),
    );
    let row = ConversationData::from_message(
        chrono::Utc::now(),
        0,
        "run",
        Message::Assistant(AssistantMessage::new(vec![AssistantContent::ToolCall(
            call,
        )])),
        None,
        false,
        Some(json!({"protocol":{"request_id":"request-a"}})),
    );
    let seq = row.append_import(store.conversation_pool()).await.unwrap();
    snapshots::freeze(store.conversation_pool(), "request-b", vec![binding("B")])
        .await
        .unwrap();
    let loaded = ConversationData::find_by_id(store.read_pool(), &seq)
        .await
        .unwrap();
    let presentation = &loaded.tool_presentations[&0];
    assert_eq!(presentation.emoji, "A");
    assert_eq!(presentation.icons.len(), 1);
    let hash = presentation.icons[0].src.rsplit('/').next().unwrap();
    let (mime, bytes) = resources::public_resource(store.read_pool(), hash)
        .await
        .unwrap();
    assert_eq!(mime, "image/svg+xml");
    assert_eq!(bytes, b"<svg>A</svg>");
}
#[tokio::test]
async fn backup_import_has_resource_closure_and_a_new_generation() {
    let (_temp, store) = session().await;
    let row = ConversationData::from_message(
        chrono::Utc::now(),
        0,
        "run",
        Message::user("large".repeat(2000)),
        None,
        false,
        None,
    );
    row.append_import(store.conversation_pool()).await.unwrap();
    let temp = tempfile::tempdir().unwrap();
    let backup = temp.path().join("backup.db");
    maintenance::export(store.conversation_pool(), &backup)
        .await
        .unwrap();
    let directory = temp.path().join("imported");
    tokio::fs::create_dir_all(&directory).await.unwrap();
    maintenance::import(&backup, &directory.join("conversation.db"), "imported")
        .await
        .unwrap();
    let restored = SessionStore::open_existing("imported".into(), &directory)
        .await
        .unwrap();
    let rows = ConversationData::get_epoch(restored.read_pool(), None)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        serde_json::to_value(&rows[0].message).unwrap(),
        serde_json::to_value(row.message).unwrap()
    );
    let old: String = sqlx::query_scalar("SELECT store_generation FROM session_meta")
        .fetch_one(store.read_pool())
        .await
        .unwrap();
    let new: String = sqlx::query_scalar("SELECT store_generation FROM session_meta")
        .fetch_one(restored.read_pool())
        .await
        .unwrap();
    assert_ne!(old, new);
}

#[tokio::test]
async fn pagination_binds_generation_history_and_a_fixed_upper_bound() {
    let (_temp, store) = session().await;
    for n in 0..5 {
        ConversationData::from_message(
            chrono::Utc::now(),
            0,
            "run",
            Message::user(n.to_string()),
            None,
            false,
            None,
        )
        .append_import(store.conversation_pool())
        .await
        .unwrap();
    }
    let page = ConversationData::query_latest(store.read_pool(), 2)
        .await
        .unwrap();
    assert_eq!(
        page.items.iter().map(|m| m.id).collect::<Vec<_>>(),
        vec![4, 5]
    );
    let cursor = page.pagination.next_cursor.unwrap();
    ConversationData::from_message(
        chrono::Utc::now(),
        0,
        "run",
        Message::user("new"),
        None,
        false,
        None,
    )
    .append_import(store.conversation_pool())
    .await
    .unwrap();
    let page = ConversationData::query_before(store.read_pool(), &cursor, 2)
        .await
        .unwrap();
    assert_eq!(
        page.items.iter().map(|m| m.id).collect::<Vec<_>>(),
        vec![2, 3]
    );
    sqlx::query("UPDATE session_meta SET history_revision=1")
        .execute(store.conversation_pool())
        .await
        .unwrap();
    assert!(
        ConversationData::query_before(store.read_pool(), &cursor, 2)
            .await
            .unwrap_err()
            .to_string()
            .contains("resync_required")
    );
}

#[tokio::test]
async fn preview_settlement_watermark_covers_the_canonical_reply() {
    use crate::agent::journal::SqliteAgentJournal;
    use dolores_core::agent::{ModelDecision, ModelObservation, journal::Fact};
    let (_temp, store) = session().await;
    let journal = SqliteAgentJournal::new(store.clone(), None);
    journal.open(store.session_id()).await.unwrap();
    journal
        .commit(
            "begin-stream",
            vec![Fact::WorkPlanned {
                run_id: "run".into(),
                work_id: "stream".into(),
                step: 0,
                kind: "model".into(),
                input: json!({}),
            }],
        )
        .await
        .unwrap();
    preview::append(
        store.conversation_pool(),
        "stream",
        &preview::StreamContent::Text(rig_core::message::Text::new("Latest reply")),
    )
    .await
    .unwrap();
    let streaming = preview::page(store.read_pool(), None).await.unwrap();
    let before = ConversationData::query_latest(store.read_pool(), 100)
        .await
        .unwrap();
    assert!(before.items.is_empty());

    let mut reply = Message::assistant("Latest reply");
    if let Message::Assistant(message) = &mut reply {
        message.stop = Some(rig_core::message::StopReason::Stop);
    }
    let observation = ModelObservation::new(
        RecordedMessage::from(reply.clone()),
        ModelDecision::Complete,
    )
    .unwrap();
    let receipt = journal
        .commit(
            "settle-stream",
            vec![Fact::WorkSettled {
                run_id: "run".into(),
                work_id: "stream".into(),
                error: None,
                observation: serde_json::to_value(observation).unwrap(),
            }],
        )
        .await
        .unwrap();
    let sealed = preview::page(store.read_pool(), streaming.cursor.as_deref())
        .await
        .unwrap();
    assert!(sealed.reset && sealed.parts.is_empty() && sealed.cursor.is_none());
    assert_eq!(sealed.source.commit_seq, receipt.sequence as i64);
    assert_eq!(sealed.source.generation, streaming.source.generation);
    assert!(before.snapshot.require(&sealed.source).is_err());
    let canonical = ConversationData::query_latest(store.read_pool(), 100)
        .await
        .unwrap();
    canonical.snapshot.require(&sealed.source).unwrap();
    assert_eq!(canonical.items.len(), 1);
    assert_eq!(canonical.items[0].message, reply);
    journal.close().await.unwrap();
}

#[tokio::test]
async fn abandoned_visible_preview_is_sealed_once_without_admitting_partial_calls() {
    use crate::agent::journal::SqliteAgentJournal;
    use dolores_core::agent::journal::Fact;
    use preview::StreamContent;
    let (_temp, store) = session().await;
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
                    work_id: "stream".into(),
                    step: 0,
                    kind: "model".into(),
                    input: json!({}),
                },
            ],
        )
        .await
        .unwrap();
    preview::append(
        store.conversation_pool(),
        "stream",
        &StreamContent::ReasoningDelta {
            id: Some("0".into()),
            reasoning: "thinking".into(),
        },
    )
    .await
    .unwrap();
    preview::append(
        store.conversation_pool(),
        "stream",
        &StreamContent::Text(rig_core::message::Text::new("visible")),
    )
    .await
    .unwrap();
    let page = preview::page(store.read_pool(), None).await.unwrap();
    assert_eq!(page.parts.len(), 2);
    assert!(page.reset);
    let next = preview::page(store.read_pool(), page.cursor.as_deref())
        .await
        .unwrap();
    assert!(next.parts.is_empty());
    assert!(!next.reset);
    journal.close().await.unwrap();
    for _ in 0..2 {
        let reopened = SqliteAgentJournal::new(store.clone(), None);
        let context = reopened.open(store.session_id()).await.unwrap();
        assert_eq!(context.messages.len(), 1);
        assert_eq!(context.messages[0].id, preview::message_id("stream"));
        let Message::Assistant(assistant) = &context.messages[0].message else {
            panic!()
        };
        assert_eq!(assistant.content.len(), 2);
        assert_eq!(assistant.tool_calls().count(), 0);
        reopened.close().await.unwrap();
    }
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE integrity='partial'")
        .fetch_one(store.read_pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
    assert!(
        preview::page(store.read_pool(), None)
            .await
            .unwrap()
            .parts
            .is_empty()
    );
}

#[tokio::test]
async fn garbage_collection_retains_transitive_request_options_and_committed_media() {
    use dolores_core::agent::journal::Fact;
    let (_temp, store) = session().await;
    let journal = crate::agent::journal::SqliteAgentJournal::new(store.clone(), None);
    journal.open(store.session_id()).await.unwrap();
    journal
        .commit(
            "request",
            vec![Fact::StepPlanned {
                run_id: "run".into(),
                step: 0,
                version: 0,
                input_watermark: 0,
                specification: json!({"request_options":{"temperature":0.5}}),
            }],
        )
        .await
        .unwrap();
    let hash: String = sqlx::query_scalar("SELECT dependency_file_id FROM file_links")
        .fetch_one(store.read_pool())
        .await
        .unwrap();
    let unused = resources::put(
        &mut *store.conversation_pool().acquire().await.unwrap(),
        b"staged unused",
    )
    .await
    .unwrap();
    assert_eq!(
        maintenance::collect_unused(store.conversation_pool())
            .await
            .unwrap(),
        1
    );
    assert!(resources::get(store.read_pool(), &unused).await.is_err());
    assert_eq!(
        resources::json::<serde_json::Value>(store.read_pool(), &hash)
            .await
            .unwrap(),
        json!({"temperature":0.5})
    );
    journal.close().await.unwrap();
}

#[tokio::test]
async fn handoff_seed_is_observed_once_in_its_reserved_epoch_and_adopted_by_reference() {
    use dolores_core::agent::{ToolObservation, journal::Fact};
    let (_temp, store) = session().await;
    let journal = crate::agent::journal::SqliteAgentJournal::new(store.clone(), None);
    journal.open(store.session_id()).await.unwrap();
    let system = RecordedMessage::from(Message::system("rules"));
    journal
        .commit(
            "seed",
            vec![Fact::MessagesApplied {
                run_id: String::new(),
                version: 1,
                messages: vec![system.clone()],
                reset: true,
            }],
        )
        .await
        .unwrap();
    journal
        .commit(
            "plan-handoff",
            vec![Fact::WorkPlanned {
                run_id: "run".into(),
                work_id: "handoff".into(),
                step: 0,
                kind: "tool".into(),
                input: json!({}),
            }],
        )
        .await
        .unwrap();
    let mut summary = RecordedMessage::from(Message::user("next context summary"));
    summary.synthetic_by = Some("new_context".into());
    summary.metadata = json!({"runtime_work_id":"handoff"});
    let observed = ToolObservation {
        messages: vec![],
        new_context: Some(vec![summary.clone()]),
        unknown_effects: vec![],
    };
    journal
        .commit(
            "observe-handoff",
            vec![Fact::WorkSettled {
                run_id: "run".into(),
                work_id: "handoff".into(),
                error: None,
                observation: serde_json::to_value(observed).unwrap(),
            }],
        )
        .await
        .unwrap();
    assert_eq!(schema::current_epoch(store.read_pool()).await.unwrap(), 0);
    let observed_epoch: i64 = sqlx::query_scalar("SELECT epoch FROM messages WHERE message_id=?")
        .bind(&summary.id)
        .fetch_one(store.read_pool())
        .await
        .unwrap();
    assert_eq!(observed_epoch, 1);
    journal
        .commit(
            "handoff",
            vec![Fact::MessagesApplied {
                run_id: "run".into(),
                version: 2,
                messages: vec![system, summary.clone()],
                reset: true,
            }],
        )
        .await
        .unwrap();
    assert_eq!(schema::current_epoch(store.read_pool()).await.unwrap(), 1);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages")
        .fetch_one(store.read_pool())
        .await
        .unwrap();
    assert_eq!(count, 2);
    let observation: String =
        sqlx::query_scalar("SELECT payload_hash FROM work_observations WHERE work_id='handoff'")
            .fetch_one(store.read_pool())
            .await
            .unwrap();
    let bytes = resources::get(store.read_pool(), &observation)
        .await
        .unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("next context summary"));
    assert!(String::from_utf8_lossy(&bytes).contains(&summary.id));
    journal.close().await.unwrap();
}

#[tokio::test]
async fn late_execution_evidence_advances_watermark_without_rewriting_observed_feedback() {
    use crate::database::model::ToolInvocationData;
    use crate::tools::{ToolOrigin, ToolOutput, runtime::WorkSnapshot};
    use dolores_core::agent::journal::Fact;
    let (_temp, store) = session().await;
    let journal = crate::agent::journal::SqliteAgentJournal::new(store.clone(), None);
    journal.open(store.session_id()).await.unwrap();
    let call = ToolCall::from_wire(
        "uncertain",
        ToolFunction::new(ToolName::new("inspect").unwrap(), json!({})),
    );
    let mut assistant = RecordedMessage::from(Message::Assistant(AssistantMessage::new(vec![
        AssistantContent::ToolCall(call.clone()),
    ])));
    assistant.metadata = json!({"protocol":{"request_id":"request"}});
    journal
        .commit(
            "call",
            vec![
                Fact::MessagesApplied {
                    run_id: "run".into(),
                    version: 1,
                    messages: vec![assistant.clone()],
                    reset: false,
                },
                Fact::WorkPlanned {
                    run_id: "run".into(),
                    work_id: "tool".into(),
                    step: 0,
                    kind: "tool".into(),
                    input: json!({"call_ref":{"message_id":assistant.id,"content_index":0}}),
                },
            ],
        )
        .await
        .unwrap();
    let mut feedback = RecordedMessage::from(Message::User {
        content: vec![UserContent::ToolResult(call.result(vec![
            ToolResultContent::text("outcome unknown; inspect state"),
        ]))],
    });
    feedback.metadata = json!({"runtime_work_id":"tool","tool_execution":{"ok":false},"call_ref":{"message_id":assistant.id,"content_index":0}});
    journal
        .commit(
            "observed",
            vec![Fact::MessagesApplied {
                run_id: "run".into(),
                version: 2,
                messages: vec![feedback.clone()],
                reset: false,
            }],
        )
        .await
        .unwrap();
    let original = ConversationData::find_tool_result(store.read_pool(), 1, "uncertain")
        .await
        .unwrap()
        .unwrap();
    let before = reader::snapshot_on(&mut *store.read_pool().acquire().await.unwrap())
        .await
        .unwrap()
        .as_of_commit;
    let now = chrono::Utc::now();
    let actual = ToolInvocationData {
        runtime_id: "runtime".into(),
        origin: ToolOrigin::BuiltIn {
            tool_name: "inspect".into(),
        },
        work: WorkSnapshot {
            invocation_id: "tool".into(),
            request_id: "request".into(),
            scope_id: store.session_id().into(),
            run_id: "run".into(),
            tool_call_id: "uncertain".into(),
            tool_name: "inspect".into(),
            phase: "settled".into(),
            resources: vec![],
            admitted_at: now,
            started_at: Some(now),
            settled_at: Some(now),
        },
        outcome: Ok(ToolOutput::Text("actual success".into())),
    };
    actual.save(store.conversation_pool()).await.unwrap();
    actual.save(store.conversation_pool()).await.unwrap();
    let after = reader::snapshot_on(&mut *store.read_pool().acquire().await.unwrap())
        .await
        .unwrap()
        .as_of_commit;
    assert_eq!(after, before + 1);
    let loaded = ConversationData::find_tool_result(store.read_pool(), 1, "uncertain")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::to_value(&loaded.message).unwrap(),
        serde_json::to_value(original.message).unwrap()
    );
    assert_eq!(loaded.ext_data.unwrap()["tool_execution"]["ok"], false);
    assert_eq!(
        reader::call_execution_ids(store.read_pool(), 1, 0)
            .await
            .unwrap(),
        vec!["tool"]
    );
    let mut contradictory = actual;
    contradictory.outcome = Err("cannot change settled evidence".into());
    assert!(contradictory.save(store.conversation_pool()).await.is_err());
    journal.close().await.unwrap();
}

#[tokio::test]
async fn inline_media_nested_feedback_and_opaque_native_data_roundtrip_with_resource_closure() {
    use rig_core::message::{DocumentSourceKind, Image};
    let (_temp, store) = session().await;
    let raw = json!({"type":"raw","value":[9,8,7],"extension":"opaque must remain untouched"});
    let image = Image {
        data: DocumentSourceKind::Raw(vec![1, 2, 3, 4]),
        media_type: None,
        detail: None,
        native: None,
    };
    let message = Message::Assistant(AssistantMessage::new(vec![
        AssistantContent::Image(image).with_native(raw.clone()),
        AssistantContent::Opaque(rig_core::message::Opaque {
            item: raw,
            replay: false,
        }),
    ]));
    let row = ConversationData::from_message(
        chrono::Utc::now(),
        0,
        "run",
        message.clone(),
        None,
        false,
        None,
    );
    let seq = row.append_import(store.conversation_pool()).await.unwrap();
    let json: String = sqlx::query_scalar("SELECT content_json FROM messages WHERE seq=?")
        .bind(seq)
        .fetch_one(store.read_pool())
        .await
        .unwrap();
    assert!(json.contains("$file"));
    let loaded = ConversationData::find_by_id(store.read_pool(), &seq)
        .await
        .unwrap();
    let _ = loaded;
    let canonical = records::load_record_on(
        &mut *store.read_pool().acquire().await.unwrap(),
        &row.message_id,
    )
    .await
    .unwrap();
    let mut hydrated = vec![canonical.message];
    crate::input::prepare_media(&mut hydrated, &image_profile())
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(message).unwrap(),
        serde_json::to_value(&hydrated[0]).unwrap()
    );
    maintenance::verify(store.read_pool()).await.unwrap();
    assert_eq!(
        maintenance::collect_unused(store.conversation_pool())
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn a_request_context_excludes_accepted_but_unadopted_inputs_in_the_same_epoch() {
    use dolores_core::agent::{InputReceipt, InputSubmission, journal::Fact};
    let (_temp, store) = session().await;
    let journal = crate::agent::journal::SqliteAgentJournal::new(store.clone(), None);
    journal.open(store.session_id()).await.unwrap();
    let adopted = RecordedMessage::from(Message::system("rules"));
    journal
        .commit(
            "seed",
            vec![Fact::MessagesApplied {
                run_id: String::new(),
                version: 1,
                messages: vec![adopted.clone()],
                reset: true,
            }],
        )
        .await
        .unwrap();
    let input = InputSubmission::new(vec![UserContent::text("pending")]);
    journal
        .commit(
            "pending",
            vec![Fact::InputAccepted {
                source: None,
receipt: InputReceipt {
            origin: Default::default(), effect: Default::default(),
                    input_id: "pending-id".into(),
                    run_id: "run".into(),
                    command_key: input.command_key.clone(),
                    fingerprint: input.fingerprint(),
                    sequence: 0,
                },
                message: Message::User {
                    content: input.content,
                },
            }],
        )
        .await
        .unwrap();
    journal
        .commit(
            "plan",
            vec![Fact::StepPlanned {
                run_id: "run".into(),
                step: 0,
                version: 1,
                input_watermark: 0,
                specification: json!({}),
            }],
        )
        .await
        .unwrap();
    let context = reader::request_context(store.read_pool(), "run", 0)
        .await
        .unwrap();
    assert_eq!(context.messages.len(), 1);
    assert_eq!(context.messages[0].id, adopted.id);
    assert_eq!(
        ConversationData::get_epoch(store.read_pool(), Some(0))
            .await
            .unwrap()
            .len(),
        2
    );
    journal.close().await.unwrap();
}

#[tokio::test]
async fn accepted_binary_documents_survive_private_file_loss_and_regenerate_for_model_input() {
    use rig_core::message::{DocumentData, DocumentSourceKind};
    let (_temp, store) = session().await;
    let bytes = vec![0xff, 0, 1, 2, 0xff];
    let source = store.root().join("original.bin");
    tokio::fs::write(&source, &bytes).await.unwrap();
    let input = vec![UserContent::document_url(
        url::Url::from_file_path(&source).unwrap().as_str(),
        None,
    )];
    let captured = crate::input::capture_user_content(input, store.private_dir(), "run")
        .await
        .unwrap();
    assert!(captured.iter().any(|p|matches!(p,UserContent::Document(d) if matches!(&d.data,DocumentData::File(DocumentSourceKind::Raw(data)) if *data==bytes))));
    let row = ConversationData::from_message(
        chrono::Utc::now(),
        0,
        "run",
        Message::User { content: captured },
        None,
        false,
        None,
    );
    let seq = row.append_import(store.conversation_pool()).await.unwrap();
    tokio::fs::remove_file(source).await.unwrap();
    let _ = seq;
    let loaded = records::load_record_on(
        &mut *store.read_pool().acquire().await.unwrap(),
        &row.message_id,
    )
    .await
    .unwrap();
    let mut projected = vec![loaded.message.clone()];
    crate::input::prepare_documents(&mut projected, store.private_dir())
        .await
        .unwrap();
    let cache = store
        .private_dir()
        .root()
        .join("documents")
        .join(format!("{}.bin", blake3::hash(&bytes).to_hex()));
    assert_eq!(tokio::fs::read(&cache).await.unwrap(), bytes);
    tokio::fs::remove_dir_all(store.private_dir().root())
        .await
        .unwrap();
    crate::input::prepare_documents(&mut projected, store.private_dir())
        .await
        .unwrap();
    let mut regenerated = vec![loaded.message];
    crate::input::prepare_documents(&mut regenerated, store.private_dir())
        .await
        .unwrap();
    assert_eq!(tokio::fs::read(cache).await.unwrap(), bytes);
    maintenance::verify(store.read_pool()).await.unwrap();
}

#[tokio::test]
async fn identical_text_uses_distinct_identities_and_import_retries_resolve_one_commit() {
    let (_temp, store) = session().await;
    let first = ConversationData::from_message(
        chrono::Utc::now(),
        0,
        "run",
        Message::user("same text"),
        None,
        false,
        None,
    );
    let second = ConversationData::from_message(
        chrono::Utc::now(),
        0,
        "run",
        Message::user("same text"),
        None,
        false,
        None,
    );
    let one = first
        .append_import(store.conversation_pool())
        .await
        .unwrap();
    assert_eq!(
        first
            .append_import(store.conversation_pool())
            .await
            .unwrap(),
        one
    );
    let two = second
        .append_import(store.conversation_pool())
        .await
        .unwrap();
    assert_ne!(one, two);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM commits")
            .fetch_one(store.read_pool())
            .await
            .unwrap(),
        2
    );
}

fn image_profile() -> crate::model::ModelProfile {
    crate::model::ModelProfile::new(
        "test".into(),
        crate::model::ModelCapabilities::with_input_modality(crate::model::ModelModality::Image),
        None,
        None,
        1,
        1.0,
        0,
        json!({}),
    )
    .unwrap()
}
