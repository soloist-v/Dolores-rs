use super::*;
use crate::storage::conversation::{file_changes, maintenance};

async fn setup() -> (
    tempfile::TempDir,
    FileMutationService,
    SessionStore,
    Invocation,
) {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let session = SessionStore::open("root".into(), temp.path().join("session"), None)
        .await
        .unwrap();
    let files = FileMutationService::new(workspace, Some(session.clone()));
    let mut call = Invocation::for_tool("write_file");
    call.agent_id = "root".into();
    call.run_id = "run".into();
    (temp, files, session, call)
}
async fn write(files: &FileMutationService, call: &Invocation, value: Value) -> Result<Value> {
    files.write(serde_json::from_value(value)?, call).await
}
async fn edit(files: &FileMutationService, call: &Invocation, value: Value) -> Result<Value> {
    files.edit(serde_json::from_value(value)?, call).await
}
fn replacement(old: &str, new: &str) -> Replacement {
    Replacement {
        old_text: old.into(),
        new_text: new.into(),
    }
}

#[test]
fn batch_uses_original_positions_and_preserves_utf8_crlf() {
    assert_eq!(
        replace_original(
            "α\r\nβ\r\n",
            &[replacement("β", "α"), replacement("α", "γ")]
        )
        .unwrap(),
        "γ\r\nα\r\n"
    );
    assert_eq!(
        replace_original(
            "one two",
            &[replacement("one", "two"), replacement("two", "three")]
        )
        .unwrap(),
        "two three"
    );
}
#[test]
fn ambiguous_overlapping_empty_and_missing_matches_are_rejected() {
    for (original, edits) in [
        ("aaa", vec![replacement("aa", "b")]),
        ("abc", vec![replacement("ab", "x"), replacement("bc", "y")]),
        ("abc", vec![replacement("abc", "x"), replacement("b", "y")]),
        ("abc", vec![replacement("", "x")]),
        ("abc", vec![replacement("missing", "x")]),
    ] {
        assert!(replace_original(original, &edits).is_err());
    }
}
#[test]
fn atomic_write_rejects_external_changes_and_never_clobbers_a_new_target() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("file");
    std::fs::write(&path, "external").unwrap();
    assert!(atomic_write(&path, Some("before"), b"after").is_err());
    assert!(atomic_write(&path, None, b"after").is_err());
    assert_eq!(std::fs::read_to_string(path).unwrap(), "external");
}
#[tokio::test]
async fn rejected_batches_never_modify_files_or_create_directories() {
    let (_temp, files, session, call) = setup().await;
    for args in [
        json!({"path":"missing/nested/a", "edits":[{"old_text":"", "new_text":"a"}]}),
        json!({"path":"a", "edits":[]}),
        json!({"path":"a", "old_string":"a", "new_string":"b"}),
    ] {
        assert!(edit(&files, &call, args).await.is_err());
    }
    assert!(!files.root.join("missing").exists());
    write(&files, &call, json!({"path":"a", "content":"abc"}))
        .await
        .unwrap();
    assert!(edit(&files, &call, json!({"path":"a", "edits":[{"old_text":"a","new_text":"x"},{"old_text":"missing","new_text":"y"}]})).await.is_err());
    assert_eq!(
        std::fs::read_to_string(files.root.join("a")).unwrap(),
        "abc"
    );
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM file_mutations")
        .fetch_one(session.read_pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
}
#[tokio::test]
async fn creation_hash_guards_noops_and_net_reverts() {
    let (_temp, files, session, call) = setup().await;
    assert!(
        write(
            &files,
            &call,
            json!({"path":"missing/a", "content":"a", "expected_hash":"stale"})
        )
        .await
        .is_err()
    );
    assert!(!files.root.join("missing").exists());
    write(
        &files,
        &call,
        json!({"path":"a", "content":"", "expected_hash":".missing"}),
    )
    .await
    .unwrap();
    assert_eq!(
        file_changes::list(session.read_pool()).await.unwrap()[0].files[0].kind,
        "added"
    );
    assert!(
        write(
            &files,
            &call,
            json!({"path":"a", "content":"x", "overwrite":false})
        )
        .await
        .is_err()
    );
    assert!(
        write(
            &files,
            &call,
            json!({"path":"a", "content":"x", "expected_hash":".missing"})
        )
        .await
        .is_err()
    );
    assert_eq!(
        write(&files, &call, json!({"path":"a", "content":""}))
            .await
            .unwrap()["status"],
        "unchanged"
    );
    let mut next = call.clone();
    next.run_id = "next".into();
    write(
        &files,
        &next,
        json!({"path":"a", "content":"new\n", "expected_hash":stable_text_hash("")}),
    )
    .await
    .unwrap();
    edit(
        &files,
        &next,
        json!({"path":"a", "edits":[{"old_text":"new\n", "new_text":""}]}),
    )
    .await
    .unwrap();
    let runs = file_changes::list(session.read_pool()).await.unwrap();
    assert_eq!(runs.len(), 1); // the second run returned the existing file to its baseline
    assert!(
        file_changes::list_for_runs(session.read_pool(), Some(&["next".into()]))
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        file_changes::list_for_runs(session.read_pool(), Some(&["run".into()]))
            .await
            .unwrap()
            .len(),
        1
    );
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM file_mutations")
        .fetch_one(session.read_pool())
        .await
        .unwrap();
    assert_eq!(count, 3); // identical whole-file write did not register a mutation
}
#[tokio::test]
async fn net_diff_is_durable_and_shared_children_retain_attribution() {
    let (temp, files, session, mut call) = setup().await;
    std::fs::write(files.root.join("a"), "before\n").unwrap();
    write(&files, &call, json!({"path":"a", "content":"middle\n"}))
        .await
        .unwrap();
    call.agent_id = "child".into();
    call.tool_name = "edit_file".into();
    edit(
        &files,
        &call,
        json!({"path":"a", "edits":[{"old_text":"middle", "new_text":"after"}]}),
    )
    .await
    .unwrap();
    let runs = file_changes::list(session.read_pool()).await.unwrap();
    assert_eq!(
        (runs[0].files.len(), runs[0].additions, runs[0].deletions),
        (1, 1, 1)
    );
    let patch = file_changes::diff(session.read_pool(), "run", "a")
        .await
        .unwrap()
        .patch;
    assert!(patch.contains("-before\n+after\n"));
    assert!(!patch.contains("middle"));
    let agents: Vec<String> =
        sqlx::query_scalar("SELECT agent_id FROM file_mutations ORDER BY seq")
            .fetch_all(session.read_pool())
            .await
            .unwrap();
    assert_eq!(agents, ["root", "child"]);
    // Later disk changes do not alter recorded history, GC, or ZIP export.
    std::fs::write(files.root.join("a"), "external\n").unwrap();
    maintenance::collect_unused(session.conversation_pool())
        .await
        .unwrap();
    assert_eq!(
        file_changes::diff(session.read_pool(), "run", "a")
            .await
            .unwrap()
            .patch,
        patch
    );
    let archive = temp.path().join("changes.zip");
    maintenance::export(session.conversation_pool(), &archive)
        .await
        .unwrap();
    let imported = temp.path().join("imported");
    std::fs::create_dir(&imported).unwrap();
    maintenance::import(&archive, &imported.join("conversation.db"), "imported")
        .await
        .unwrap();
    let imported = SessionStore::open_existing("imported".into(), imported)
        .await
        .unwrap();
    assert_eq!(
        file_changes::diff(imported.read_pool(), "run", "a")
            .await
            .unwrap()
            .patch,
        patch
    );
}
#[tokio::test]
async fn external_edits_start_separate_chains_and_are_not_attributed() {
    let (_temp, files, session, call) = setup().await;
    std::fs::write(files.root.join("a"), "first\n").unwrap();
    write(&files, &call, json!({"path":"a", "content":"second\n"}))
        .await
        .unwrap();
    std::fs::write(files.root.join("a"), "external\n").unwrap();
    write(&files, &call, json!({"path":"a", "content":"last\n"}))
        .await
        .unwrap();
    let runs = file_changes::list(session.read_pool()).await.unwrap();
    assert!(runs[0].files[0].interrupted);
    assert_eq!((runs[0].additions, runs[0].deletions), (2, 2));
    let patch = file_changes::diff(session.read_pool(), "run", "a")
        .await
        .unwrap()
        .patch;
    assert!(patch.contains("-first\n+second\n"));
    assert!(patch.contains("-external\n+last\n"));
    assert!(!patch.contains("+external\n"));
}
#[tokio::test]
async fn concurrent_services_serialize_hash_preconditions() {
    let (_temp, files, session, call) = setup().await;
    std::fs::write(files.root.join("a"), "before").unwrap();
    let other = FileMutationService::new(files.root.clone(), Some(session.clone()));
    let a = write(
        &files,
        &call,
        json!({"path":"a", "content":"first", "expected_hash":stable_text_hash("before")}),
    );
    let b = write(
        &other,
        &call,
        json!({"path":"a", "content":"second", "expected_hash":stable_text_hash("before")}),
    );
    let (a, b) = tokio::join!(a, b);
    assert_ne!(a.is_ok(), b.is_ok());
    assert_eq!(
        file_changes::list(session.read_pool()).await.unwrap()[0]
            .files
            .len(),
        1
    );
}
#[tokio::test]
async fn interrupted_preparation_is_visible_without_claiming_the_write_applied() {
    let (_temp, _files, session, call) = setup().await;
    let identity = MutationIdentity {
        mutation_id: "pending".into(),
        scope_id: "run".into(),
        run_id: call.run_id,
        agent_id: call.agent_id,
        invocation_id: call.invocation_id,
        tool_name: call.tool_name,
        path: "a".into(),
    };
    file_changes::prepare(session.conversation_pool(), &identity, None, "not written")
        .await
        .unwrap();
    let runs = file_changes::list(session.read_pool()).await.unwrap();
    assert_eq!(runs[0].unsettled_count, 1);
    assert!(runs[0].files.is_empty());
    file_changes::settle(session.conversation_pool(), "pending", false)
        .await
        .unwrap();
    assert!(
        file_changes::list(session.read_pool())
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        file_changes::settle(session.conversation_pool(), "pending", true)
            .await
            .is_err()
    );
}
#[tokio::test]
async fn v4_upgrade_preserves_existing_conversation_identity() {
    let (temp, _files, session, _call) = setup().await;
    use crate::storage::conversation::{ConversationData, migration, schema};
    let message = ConversationData::from_message(
        chrono::Utc::now(),
        0,
        "old",
        rig_core::message::Message::user("original"),
        None,
        false,
        None,
    );
    let seq = message
        .append_import(session.conversation_pool())
        .await
        .unwrap();
    sqlx::raw_sql(
        "DROP TABLE message_input_sources;DROP TABLE configuration_outbox;DROP TABLE agent_configuration;ALTER TABLE input_sources DROP COLUMN document_file_id;ALTER TABLE input_sources DROP COLUMN request_digest;ALTER TABLE input_sources DROP COLUMN compiler_version;ALTER TABLE input_sources DROP COLUMN content_digest;DROP TABLE file_mutations;PRAGMA user_version=4;UPDATE session_meta SET schema_version=4;",
    )
    .execute(session.conversation_pool())
    .await
    .unwrap();
    let db = session.conversation_db().to_owned();
    session.close_pools().await;
    migration::migrate(&db, "root").await.unwrap();
    let reopened = SessionStore::open_existing("root".into(), temp.path().join("session"))
        .await
        .unwrap();
    assert_eq!(schema::version(reopened.read_pool()).await.unwrap(), schema::VERSION);
    let identity: String = sqlx::query_scalar("SELECT message_id FROM messages WHERE seq=?")
        .bind(seq)
        .fetch_one(reopened.read_pool())
        .await
        .unwrap();
    assert_eq!(identity, message.message_id);
    assert!(
        file_changes::list(reopened.read_pool())
            .await
            .unwrap()
            .is_empty()
    );
}
#[tokio::test]
async fn cancellation_and_escapes_do_not_write_or_register_changes() {
    let (_temp, files, session, mut call) = setup().await;
    assert!(
        write(&files, &call, json!({"path":"../escaped", "content":"x"}))
            .await
            .is_err()
    );
    let cancel = tokio_util::sync::CancellationToken::new();
    cancel.cancel();
    call.stop_requested = Some(cancel);
    assert!(
        write(&files, &call, json!({"path":"a", "content":"x"}))
            .await
            .is_err()
    );
    assert!(!files.root.join("a").exists());
    assert!(
        file_changes::list(session.read_pool())
            .await
            .unwrap()
            .is_empty()
    );
}
#[cfg(unix)]
#[tokio::test]
async fn aliases_share_identity_and_atomic_edits_preserve_executable_permissions() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let (_temp, files, session, call) = setup().await;
    let path = files.root.join("a");
    std::fs::write(&path, "before").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    symlink(&path, files.root.join("alias")).unwrap();
    write(&files, &call, json!({"path":"alias", "content":"after"}))
        .await
        .unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o755
    );
    assert_eq!(
        file_changes::list(session.read_pool()).await.unwrap()[0].files[0].path,
        "a"
    );
}
