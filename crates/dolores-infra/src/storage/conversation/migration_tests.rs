use super::*;
use crate::{database::crud::open_sqlite_pool, storage::SessionStore};
use dolores_core::agent::{journal::*, *};
use rig_core::message::{
    AssistantContent, AssistantMessage, Message, ToolCall, ToolFunction, ToolName,
    ToolResultContent, UserContent,
};
use serde_json::{Value, json};

async fn legacy_pool(path: &std::path::Path) -> sqlx::SqlitePool {
    let pool = open_sqlite_pool(path).await.unwrap();
    sqlx::raw_sql("CREATE TABLE messages(id INTEGER PRIMARY KEY,ts TEXT NOT NULL,epoch INTEGER NOT NULL,run_id TEXT,message_json TEXT,message_type TEXT,user_content_type TEXT,assistant_content_type TEXT,synthetic_by TEXT,is_final_response INTEGER,ext_data TEXT); CREATE TABLE agent_commits(sequence INTEGER PRIMARY KEY,commit_key TEXT,facts TEXT); CREATE TABLE agent_plan_objects(digest TEXT PRIMARY KEY,sdk_options TEXT); CREATE TABLE message_media(id INTEGER PRIMARY KEY,conversation_id INTEGER,data BLOB);").execute(&pool).await.unwrap();
    pool
}
async fn old_message(pool: &sqlx::SqlitePool, seq: i64, record: &RecordedMessage) {
    sqlx::query("INSERT INTO messages(id,ts,epoch,run_id,message_json,message_type,is_final_response,ext_data) VALUES(?,?,1,'run',?,'User',?,?)").bind(seq).bind(chrono::Utc::now().to_rfc3339()).bind(serde_json::to_string(&record.message).unwrap()).bind(record.final_response).bind(serde_json::to_string(&record.metadata).unwrap()).execute(pool).await.unwrap();
}
async fn old_commit(pool: &sqlx::SqlitePool, sequence: i64, key: &str, facts: Vec<Fact>) {
    let mut value = serde_json::to_value(facts).unwrap();
    // Historical envelopes predate stable MessageId.
    fn strip(value: &mut Value) {
        match value {
            Value::Object(object) => {
                if object.contains_key("message") && object.contains_key("metadata") {
                    object.remove("id");
                }
                for v in object.values_mut() {
                    strip(v);
                }
            }
            Value::Array(values) => {
                for v in values {
                    strip(v);
                }
            }
            _ => {}
        }
    }
    strip(&mut value);
    sqlx::query("INSERT INTO agent_commits VALUES(?,?,?)")
        .bind(sequence)
        .bind(key)
        .bind(serde_json::to_string(&value).unwrap())
        .execute(pool)
        .await
        .unwrap();
}
#[tokio::test]
async fn explicit_migration_preserves_sequence_receipts_context_calls_and_options() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("conversation.db");
    let pool = legacy_pool(&path).await;
    let system = RecordedMessage::from(Message::system("rules"));
    let mut input = RecordedMessage::from(Message::user("question"));
    input.metadata = json!({"runtime_input_id":"input"});
    let call = ToolCall::from_wire(
        "wire",
        ToolFunction::new(
            ToolName::new("inspect").unwrap(),
            json!({"arbitrary":{"type":"raw","value":[1]}}),
        ),
    );
    let mut assistant = RecordedMessage::from(Message::Assistant(AssistantMessage::new(vec![
        AssistantContent::ToolCall(call.clone()),
    ])));
    if let Message::Assistant(message) = &mut assistant.message {
        message.stop = Some(rig_core::message::StopReason::ToolUse);
    }
    assistant.metadata = json!({"runtime_work_id":"model","protocol":{"request_id":"request"},"tool_calls":{"wire":{"emoji":"📚","origin":{"kind":"built_in","tool_name":"inspect"}}}});
    let mut result = RecordedMessage::from(Message::User {
        content: vec![UserContent::ToolResult(
            call.result(vec![ToolResultContent::text("observed")]),
        )],
    });
    result.metadata =
        json!({"runtime_work_id":"tool","request_id":"request","tool_execution":{"ok":true}});
    for (seq, record) in [(1, &system), (3, &input), (7, &assistant), (8, &result)] {
        old_message(&pool, seq, record).await;
    }
    old_commit(
        &pool,
        1,
        "seed",
        vec![Fact::MessagesApplied {
            run_id: String::new(),
            version: 1,
            messages: vec![system],
            reset: true,
        }],
    )
    .await;
    let receipt = InputReceipt {
            origin: Default::default(), effect: Default::default(),
        input_id: "input".into(),
        run_id: "run".into(),
        command_key: "input-command".into(),
        fingerprint: "original-fingerprint".into(),
        sequence: 2,
    };
    old_commit(
        &pool,
        2,
        "input:input-command",
        vec![
            Fact::RunQueued {
                run_id: "run".into(),
            },
            Fact::InputAccepted {
                source: None,
receipt: receipt.clone(),
                message: input.message.clone(),
            },
        ],
    )
    .await;
    old_commit(
        &pool,
        3,
        "adopt-input",
        vec![
            Fact::InputsApplied {
                run_id: "run".into(),
                inputs: vec!["input".into()],
                version: 2,
            },
            Fact::MessagesApplied {
                run_id: "run".into(),
                version: 2,
                messages: vec![input],
                reset: false,
            },
        ],
    )
    .await;
    sqlx::query("INSERT INTO agent_plan_objects VALUES('old-hash','{\"temperature\":0.3}')")
        .execute(&pool)
        .await
        .unwrap();
    old_commit(
        &pool,
        4,
        "plan",
        vec![
            Fact::StepPlanned {
                run_id: "run".into(),
                step: 0,
                version: 2,
                input_watermark: 2,
                specification: json!({"request_options_ref":"old-hash"}),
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
    .await;
    old_commit(
        &pool,
        5,
        "observe",
        vec![Fact::WorkSettled {
            run_id: "run".into(),
            work_id: "model".into(),
            error: None,
            observation: serde_json::to_value(
                ModelObservation::new(assistant.clone(), ModelDecision::Tools).unwrap(),
            )
            .unwrap(),
        }],
    )
    .await;
    old_commit(
        &pool,
        6,
        "call",
        vec![
            Fact::MessagesApplied {
                run_id: "run".into(),
                version: 3,
                messages: vec![assistant],
                reset: false,
            },
            Fact::WorkPlanned {
                run_id: "run".into(),
                work_id: "tool".into(),
                step: 0,
                kind: "tool".into(),
                input: json!({}),
            },
        ],
    )
    .await;
    old_commit(
        &pool,
        7,
        "feedback",
        vec![Fact::WorkSettled {
            run_id: "run".into(),
            work_id: "tool".into(),
            error: None,
            observation: serde_json::to_value(ToolObservation {
                messages: vec![result.clone()],
                new_context: None,
                unknown_effects: vec![],
            })
            .unwrap(),
        }],
    )
    .await;
    old_commit(
        &pool,
        8,
        "finish",
        vec![
            Fact::MessagesApplied {
                run_id: "run".into(),
                version: 4,
                messages: vec![result],
                reset: false,
            },
            Fact::RunFinished {
                outcome: RunOutcome {
            answer_message_ids: vec![],
                    run_id: "run".into(),
                    intent: EndIntent::Completed,
                    final_answer: String::new(),
                    steps: 1,
                    cleanup_errors: vec![],
                    unknown_effects: vec![],
                },
            },
        ],
    )
    .await;
    pool.close().await;
    // A history open cannot silently migrate or initialize the source.
    assert!(
        SessionStore::open_existing("legacy".into(), temp.path())
            .await
            .is_err()
    );
    let report = migration::migrate(&path, "legacy").await.unwrap().unwrap();
    assert!(report.backup.is_file());
    assert_eq!(report.messages, 4);
    let store = SessionStore::open_existing("legacy".into(), temp.path())
        .await
        .unwrap();
    let all = ConversationData::get_epoch(store.read_pool(), None)
        .await
        .unwrap();
    assert_eq!(
        all.iter().map(|r| r.id).collect::<Vec<_>>(),
        vec![1, 3, 7, 8]
    );
    let context = facts::restored(store.read_pool()).await.unwrap();
    assert_eq!(context.messages.len(), 4);
    assert_eq!(context.version, 4);
    let found = crate::agent::journal::SqliteAgentJournal::lookup_input(&store, "input-command")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.0, receipt);
    assert_eq!(found.1, "applied");
    let feedback = ConversationData::find_tool_result(store.read_pool(), 7, "wire")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(feedback.id, 8);
    assert_eq!(all[2].tool_presentations[&0].emoji, "📚");
    let option: String = sqlx::query_scalar("SELECT dependency_file_id FROM file_links")
        .fetch_one(store.read_pool())
        .await
        .unwrap();
    maintenance::collect_unused(store.conversation_pool())
        .await
        .unwrap();
    assert_eq!(
        resources::json::<Value>(store.read_pool(), &option)
            .await
            .unwrap(),
        json!({"temperature":0.3})
    );
}
#[tokio::test]
async fn migration_keeps_deleted_journal_records_in_archive_without_faking_new_timeline_rows() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("conversation.db");
    let pool = legacy_pool(&path).await;
    let receipt = InputReceipt {
            origin: Default::default(), effect: Default::default(),
        input_id: "deleted-input".into(),
        run_id: "run".into(),
        command_key: "deleted".into(),
        fingerprint: "fingerprint".into(),
        sequence: 1,
    };
    old_commit(
        &pool,
        1,
        "input:deleted",
        vec![
            Fact::RunQueued {
                run_id: "run".into(),
            },
            Fact::InputAccepted {
                source: None,
                receipt,
                message: Message::user("old deleted user input"),
            },
        ],
    )
    .await;
    pool.close().await;
    let report = migration::migrate(&path, "legacy").await.unwrap().unwrap();
    assert_eq!(report.messages, 0);
    assert_eq!(report.archived_records, 1);
    let store = SessionStore::open_existing("legacy".into(), temp.path())
        .await
        .unwrap();
    let row = crate::agent::journal::SqliteAgentJournal::lookup_input(&store, "deleted")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.0.input_id, "deleted-input");
    assert!(
        ConversationData::get_epoch(store.read_pool(), None)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
#[ignore = "requires explicit read-only copies in DOLORES_LEGACY_FIXTURE_DIR"]
async fn historical_database_rehearsal() {
    let root = std::path::PathBuf::from(
        std::env::var("DOLORES_LEGACY_FIXTURE_DIR").expect("fixture directory"),
    );
    let mut count = 0;
    for entry in std::fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let id = entry.file_name().into_string().unwrap();
        let source = entry.path().join("conversation.db");
        if !source.is_file() {
            continue;
        }
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("conversation.db");
        std::fs::copy(source, &path).unwrap();
        migration::migrate(&path, &id)
            .await
            .unwrap_or_else(|e| panic!("migration fixture {id}: {e:#}"));
        let store = SessionStore::open_existing(id.clone(), temp.path())
            .await
            .unwrap();
        maintenance::verify(store.read_pool()).await.unwrap();
        let journal = crate::agent::journal::SqliteAgentJournal::new(store.clone(), None);
        journal.open(&id).await.unwrap();
        journal.close().await.unwrap();
        store.close_pools().await;
        count += 1;
    }
    assert!(count > 0, "no historical fixtures supplied");
    println!(
        "Verified {count} historical database snapshots; original databases were not modified."
    );
}
