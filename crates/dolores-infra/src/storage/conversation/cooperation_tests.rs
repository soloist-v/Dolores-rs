use super::*;
use crate::{agent::journal::SqliteAgentJournal, storage::SessionStore};
use dolores_core::agent::{cooperation::ControlEvent, journal::*, *};
use rig_core::message::{Message, UserContent};
use serde_json::json;

fn submission() -> InputSubmission {
    InputSubmission {
        source: None,
        command_key: "message".into(),
        content: vec![UserContent::text("peer evidence ".repeat(5000))],
        origin: InputOrigin::Agent {
            sender_agent: "source".into(),
            sender_run: "root".into(),
            sender_work: "send-work".into(),
            scope_id: "root".into(),
            in_reply_to: None,
        },
        effect: InputEffect::Cooperate,
    }
}
fn receipt(input: &InputSubmission) -> InputReceipt {
    InputReceipt {
        input_id: input.command_key.clone(),
        command_key: input.command_key.clone(),
        run_id: "target-run".into(),
        fingerprint: input.fingerprint(),
        sequence: 0,
        origin: input.origin.clone(),
        effect: input.effect,
    }
}

#[tokio::test]
async fn peer_inputs_keep_provenance_outside_dialogue_and_control_files_survive_archive_and_gc() {
    let temp = tempfile::tempdir().unwrap();
    let store = SessionStore::open("target".into(), temp.path().join("target"), None)
        .await
        .unwrap();
    let journal = SqliteAgentJournal::new(store.clone(), None);
    journal.open("target").await.unwrap();
    let input = submission();
    let r = receipt(&input);
    journal
        .commit(
            "input:message",
            vec![
                Fact::RunQueued {
                    run_id: r.run_id.clone(),
                },
                Fact::InputAccepted {
                    source: None,
                    receipt: r.clone(),
                    message: Message::User {
                        content: input.content.clone(),
                    },
                },
            ],
        )
        .await
        .unwrap();
    let loaded =
        records::load_record_on(&mut store.read_pool().acquire().await.unwrap(), "message")
            .await
            .unwrap();
    assert_eq!(loaded.metadata["input_origin"]["sender_agent"], "source");
    assert_eq!(loaded.metadata["input_effect"], "cooperate");
    assert!(
        ConversationData::recent_user_inputs(store.read_pool(), 10)
            .await
            .unwrap()
            .is_empty()
    );
    let source_kind: String =
        sqlx::query_scalar("SELECT source_kind FROM messages WHERE message_id='message'")
            .fetch_one(store.read_pool())
            .await
            .unwrap();
    assert_eq!(source_kind, "runtime");
    journal
        .commit(
            "delivery:message:prepared",
            vec![Fact::Control {
                scope_id: "root".into(),
                event: ControlEvent::DeliveryPrepared {
                    message_id: "message".into(),
                    target_agent: "target".into(),
                    requested_run: None,
                    input,
                },
            }],
        )
        .await
        .unwrap();
    let envelope: String = sqlx::query_scalar(
        "SELECT facts_json FROM commits WHERE command_key='delivery:message:prepared'",
    )
    .fetch_one(store.read_pool())
    .await
    .unwrap();
    assert!(!envelope.contains("peer evidence"));
    maintenance::collect_unused(store.conversation_pool())
        .await
        .unwrap();
    assert!(matches!(
        &journal
            .resolve("delivery:message:prepared")
            .await
            .unwrap()
            .unwrap()
            .facts[0],
        Fact::Control {
            event: ControlEvent::DeliveryPrepared { .. },
            ..
        }
    ));
    let archive = temp.path().join("export.zip");
    maintenance::export(store.conversation_pool(), &archive)
        .await
        .unwrap();
    let imported = temp.path().join("imported");
    std::fs::create_dir_all(&imported).unwrap();
    maintenance::import(&archive, &imported.join("conversation.db"), "copy")
        .await
        .unwrap();
    let imported = SessionStore::open_existing("copy".into(), &imported)
        .await
        .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM agent_control_records")
            .fetch_one(imported.read_pool())
            .await
            .unwrap(),
        1
    );
    maintenance::verify(imported.read_pool()).await.unwrap();
    journal.close().await.unwrap();
}

#[tokio::test]
async fn process_loss_resolves_target_acceptance_even_when_source_has_no_unfinished_run() {
    let temp = tempfile::tempdir().unwrap();
    let source = SessionStore::open("source".into(), temp.path().join("source"), None)
        .await
        .unwrap();
    let target = SessionStore::open("target".into(), temp.path().join("target"), None)
        .await
        .unwrap();
    let global = crate::database::crud::open_sqlite_pool(&temp.path().join("global.db"))
        .await
        .unwrap();
    sqlx::raw_sql("CREATE TABLE sessions(id TEXT PRIMARY KEY,conversation_path TEXT NOT NULL,latest_usage_json TEXT);CREATE TABLE conversation_projection(session_id TEXT PRIMARY KEY,generation TEXT NOT NULL,commit_seq INTEGER NOT NULL);").execute(&global).await.unwrap();
    for store in [&source, &target] {
        sqlx::query("INSERT INTO sessions VALUES(?,?,NULL)")
            .bind(store.session_id())
            .bind(store.conversation_db().to_string_lossy().as_ref())
            .execute(&global)
            .await
            .unwrap();
    }
    let original = SqliteAgentJournal::new(source.clone(), Some(global.clone()));
    original.open("source").await.unwrap();
    let input = submission();
    let r = receipt(&input);
    original
        .commit(
            "scope",
            vec![
                Fact::Control {
                    scope_id: "root".into(),
                    event: ControlEvent::ScopeOpened {
                        root_agent: "source".into(),
                    },
                },
                Fact::Control {
                    scope_id: "root".into(),
                    event: ControlEvent::AgentReserved {
                        agent_id: "target".into(),
                        parent_id: "source".into(),
                        title: "Child".into(),
                        task: "Investigate".into(),
                    },
                },
                Fact::Control {
                    scope_id: "root".into(),
                    event: ControlEvent::RunReserved {
                        agent_id: "target".into(),
                        run_id: "target-run".into(),
                    },
                },
                Fact::Control {
                    scope_id: "root".into(),
                    event: ControlEvent::DeliveryPrepared {
                        message_id: "message".into(),
                        target_agent: "target".into(),
                        requested_run: None,
                        input: input.clone(),
                    },
                },
            ],
        )
        .await
        .unwrap();
    let receiving = SqliteAgentJournal::new(target.clone(), None);
    receiving.open("target").await.unwrap();
    receiving
        .commit(
            "input:message",
            vec![
                Fact::RunQueued {
                    run_id: r.run_id.clone(),
                },
                Fact::InputAccepted {
                    source: None,
                    receipt: r,
                    message: Message::User {
                        content: input.content,
                    },
                },
            ],
        )
        .await
        .unwrap();
    receiving.close().await.unwrap();
    original.close().await.unwrap();
    for _ in 0..2 {
        let recovered = SqliteAgentJournal::new(source.clone(), Some(global.clone()));
        recovered.open("source").await.unwrap();
        recovered.close().await.unwrap();
    }
    let hash: String = sqlx::query_scalar(
        "SELECT payload_hash FROM agent_control_records WHERE event_kind='delivery_settled'",
    )
    .fetch_one(source.read_pool())
    .await
    .unwrap();
    let event: ControlEvent = resources::json(source.read_pool(), &hash).await.unwrap();
    for kind in ["run_bound", "run_notice_settled"] {
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM agent_control_records WHERE event_kind=?"
            )
            .bind(kind)
            .fetch_one(source.read_pool())
            .await
            .unwrap(),
            1
        );
    }
    assert!(
        matches!(event,ControlEvent::DeliverySettled{receipt:Some(InputReceipt{run_id,..}),error:None,..} if run_id=="target-run")
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM agent_control_records WHERE event_kind='scope_closed'"
        )
        .fetch_one(source.read_pool())
        .await
        .unwrap(),
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM inputs")
            .fetch_one(target.read_pool())
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn v3_upgrade_only_adds_coordination_metadata_and_preserves_dialogue_identity() {
    let temp = tempfile::tempdir().unwrap();
    let store = SessionStore::open("upgrade".into(), temp.path(), None)
        .await
        .unwrap();
    let record = RecordedMessage::from(Message::user("original"));
    let id = record.id.clone();
    let journal = SqliteAgentJournal::new(store.clone(), None);
    journal.open("upgrade").await.unwrap();
    journal
        .commit(
            "original",
            vec![Fact::MessagesApplied {
                run_id: String::new(),
                version: 1,
                messages: vec![record],
                reset: false,
            }],
        )
        .await
        .unwrap();
    journal.close().await.unwrap();
    sqlx::raw_sql("DROP TABLE message_input_sources;DROP TABLE configuration_outbox;DROP TABLE agent_configuration;DROP TABLE input_sources;DROP TABLE agent_control_records;DROP TABLE file_mutations;PRAGMA user_version=3;UPDATE session_meta SET schema_version=3;").execute(store.conversation_pool()).await.unwrap();
    let path = store.conversation_db().to_owned();
    store.close_pools().await;
    migration::migrate(&path, "upgrade").await.unwrap();
    let reopened = SessionStore::open_existing("upgrade".into(), temp.path())
        .await
        .unwrap();
    let loaded = records::load_record_on(&mut reopened.read_pool().acquire().await.unwrap(), &id)
        .await
        .unwrap();
    assert_eq!(loaded.id, id);
    assert_eq!(
        serde_json::to_value(loaded.message).unwrap(),
        json!({"role":"user","content":[{"type":"text","text":"original"}]})
    );
    assert_eq!(
        schema::version(reopened.read_pool()).await.unwrap(),
        schema::VERSION
    );
    maintenance::verify(reopened.read_pool()).await.unwrap();
}
