use super::*;
use crate::{agent::journal::SqliteAgentJournal, input::document::*, storage::SessionStore};
use dolores_core::agent::{journal::*, *};
use rig_core::message::{Message, UserContent};
use serde_json::json;
use std::collections::BTreeMap;
const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a6XkAAAAASUVORK5CYII=";
fn fixture() -> (
    UserDocument,
    BTreeMap<String, Vec<u8>>,
    InputSource,
    Vec<UserContent>,
) {
    use base64::Engine;
    let image = base64::engine::general_purpose::STANDARD
        .decode(PNG)
        .unwrap();
    let text = " 原文\r\n🙂 [[ref:not-a-reference]]\n"
        .repeat(1200)
        .into_bytes();
    let image_id = blake3::hash(&image).to_hex().to_string();
    let text_id = blake3::hash(&text).to_hex().to_string();
    let document = UserDocument {
        version: 1,
        body: "A[[ref:image]]B[[ref:text]]C[[ref:image]]D".into(),
        resources: BTreeMap::from([
            (
                "image".into(),
                Resource::ImageAttachment {
                    detail: None,
                    label: "图片".into(),
                    source: FileSource::OwnedFile {
                        file_id: image_id.clone(),
                    },
                },
            ),
            (
                "text".into(),
                Resource::TextAttachment {
                    label: "原文".into(),
                    source: FileSource::OwnedFile {
                        file_id: text_id.clone(),
                    },
                },
            ),
        ]),
    };
    let files = BTreeMap::from([(image_id, image), (text_id, text)]);
    let content = document.compile(&files, "input").unwrap();
    let source = InputSource {
        format: "dolores.user_document".into(),
        version: 1,
        value: json!({"document":document,"requestDigest":"request","compilerVersion":1,"contentDigest":blake3::hash(&serde_json::to_vec(&content).unwrap()).to_hex().to_string()}),
        files: files
            .values()
            .map(|data| InputSourceFile {
                media_type: "application/octet-stream".into(),
                data: data.clone(),
            })
            .collect(),
    };
    (document, files, source, content)
}
#[test]
fn compilation_keeps_images_and_verbatim_text_at_each_occurrence() {
    let (_, files, _, content) = fixture();
    assert!(matches!(&content[0],UserContent::Text(t) if t.text=="A"));
    assert!(matches!(&content[1], UserContent::Image(_)));
    assert!(matches!(&content[2],UserContent::Text(t) if t.text=="B"));
    let images = content
        .iter()
        .filter(|p| matches!(p, UserContent::Image(_)))
        .count();
    assert_eq!(images, 2);
    let text = files
        .values()
        .find(|bytes| !bytes.starts_with(b"\x89PNG"))
        .unwrap();
    assert!(
        content
            .iter()
            .any(|p| matches!(p,UserContent::Text(t) if t.text.as_bytes()==text))
    );
    assert!(matches!(&content[content.len()-1],UserContent::Text(t) if t.text=="D"));
}
#[test]
fn image_path_is_only_a_file_reference_and_missing_bindings_are_errors() {
    let mut document = UserDocument {
        version: 1,
        body: "[[ref:file]]".into(),
        resources: BTreeMap::from([(
            "file".into(),
            Resource::FileReference {
                label: "a.png".into(),
                source: FileSource::HostPath {
                    host_id: "host".into(),
                    path: "/a.png".into(),
                },
            },
        )]),
    };
    assert!(
        document
            .compile(&BTreeMap::new(), "input")
            .unwrap()
            .iter()
            .all(|p| matches!(p, UserContent::Text(_)))
    );
    document.body = "[[ref:unknown]]".into();
    assert!(document.validate().is_err());
    document.body = "plain".into();
    assert!(document.validate().is_err());
}
#[tokio::test]
async fn sources_commit_with_inputs_survive_gc_archive_and_child_copy() {
    let temp = tempfile::tempdir().unwrap();
    let parent = SessionStore::open("parent".into(), temp.path().join("parent"), None)
        .await
        .unwrap();
    let journal = SqliteAgentJournal::new(parent.clone(), None);
    journal.open("parent").await.unwrap();
    let (_, files, source, content) = fixture();
    let input = InputSubmission {
        command_key: "input".into(),
        content: content.clone(),
        source: Some(source.clone()),
        origin: Default::default(),
        effect: Default::default(),
    };
    let receipt = InputReceipt {
        input_id: "input".into(),
        command_key: "input".into(),
        fingerprint: input.fingerprint(),
        run_id: "run".into(),
        sequence: 0,
        origin: Default::default(),
        effect: Default::default(),
    };
    journal
        .commit(
            "input:input",
            vec![
                Fact::RunQueued {
                    run_id: "run".into(),
                },
                Fact::InputAccepted {
                    receipt,
                    message: Message::User { content },
                    source: Some(source.clone()),
                },
            ],
        )
        .await
        .unwrap();
    let committed = journal.resolve("input:input").await.unwrap().unwrap();
    let Fact::InputAccepted {
        source: Some(actual),
        ..
    } = &committed.facts[1]
    else {
        panic!("source missing")
    };
    assert_eq!(
        serde_json::to_value(actual).unwrap(),
        serde_json::to_value(&source).unwrap()
    );
    let raw: String =
        sqlx::query_scalar("SELECT content_json FROM messages WHERE message_id='input'")
            .fetch_one(parent.read_pool())
            .await
            .unwrap();
    assert!(!raw.contains(PNG));
    let record = records::load_record_on(&mut parent.read_pool().acquire().await.unwrap(), "input")
        .await
        .unwrap();
    assert!(record.metadata["input_document"].is_object());
    let child = SessionStore::open("child".into(), temp.path().join("child"), None)
        .await
        .unwrap();
    let child_journal = SqliteAgentJournal::new(child.clone(), None);
    child_journal.open("child").await.unwrap();
    child_journal
        .commit(
            "seed",
            vec![Fact::MessagesApplied {
                run_id: "".into(),
                version: 1,
                messages: vec![record],
                reset: false,
            }],
        )
        .await
        .unwrap();
    child_journal.close().await.unwrap();
    journal.close().await.unwrap();
    maintenance::collect_unused(child.conversation_pool())
        .await
        .unwrap();
    for (id, bytes) in &files {
        assert_eq!(
            resources::get_on(&mut child.read_pool().acquire().await.unwrap(), id)
                .await
                .unwrap(),
            *bytes
        );
    }
    let archive = temp.path().join("saved.zip");
    maintenance::export(child.read_pool(), &archive)
        .await
        .unwrap();
    parent.close_pools().await;
    child.close_pools().await;
    std::fs::remove_dir_all(temp.path().join("parent")).unwrap();
    std::fs::remove_dir_all(temp.path().join("child")).unwrap();
    let dest = temp.path().join("restored/conversation.db");
    std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
    maintenance::import(&archive, &dest, "restored")
        .await
        .unwrap();
    let restored = SessionStore::open_existing("restored".into(), dest.parent().unwrap())
        .await
        .unwrap();
    for (id, bytes) in &files {
        assert_eq!(
            resources::get_on(&mut restored.read_pool().acquire().await.unwrap(), id)
                .await
                .unwrap(),
            *bytes
        );
    }
    let record =
        records::load_record_on(&mut restored.read_pool().acquire().await.unwrap(), "input")
            .await
            .unwrap();
    assert!(record.metadata["input_document"].is_object());
}

#[tokio::test]
async fn inconsistent_document_evidence_rolls_back_the_whole_acceptance() {
    let temp = tempfile::tempdir().unwrap();
    let store = SessionStore::open("rollback".into(), temp.path().join("session"), None)
        .await
        .unwrap();
    let journal = SqliteAgentJournal::new(store.clone(), None);
    journal.open("rollback").await.unwrap();
    let (_, _, source, _) = fixture();
    let result = journal
        .commit(
            "invalid",
            vec![
                Fact::RunQueued {
                    run_id: "run".into(),
                },
                Fact::InputAccepted {
                    receipt: InputReceipt {
                        input_id: "input".into(),
                        command_key: "input".into(),
                        run_id: "run".into(),
                        fingerprint: "x".into(),
                        sequence: 0,
                        origin: Default::default(),
                        effect: Default::default(),
                    },
                    message: Message::User {
                        content: vec![UserContent::text("different")],
                    },
                    source: Some(source),
                },
            ],
        )
        .await;
    assert!(result.is_err());
    for table in [
        "inputs",
        "messages",
        "input_sources",
        "message_input_sources",
    ] {
        let count: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
                .fetch_one(store.read_pool())
                .await
                .unwrap();
        assert_eq!(count, 0);
    }
    journal.close().await.unwrap();
}
