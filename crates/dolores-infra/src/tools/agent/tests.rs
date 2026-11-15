use super::*;
use crate::{
    database::model::ConversationData,
    storage::{SessionStore, conversation::records},
};
use dolores_core::agent::{EndIntent, RecordedMessage, RunOutcome};
use rig_core::message::{
    AssistantContent, AssistantMessage, ImageMediaType, Message, ToolCall, ToolFunction, ToolName,
    ToolResult, UserContent,
};

#[tokio::test]
async fn wait_transfers_complete_public_text_and_typed_images_into_the_parent_file_store() {
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a6XkAAAAASUVORK5CYII=";
    let temp = tempfile::tempdir().unwrap();
    let child = SessionStore::open("child".into(), temp.path().join("child"), None)
        .await
        .unwrap();
    let parent = SessionStore::open("parent".into(), temp.path().join("parent"), None)
        .await
        .unwrap();
    let UserContent::Image(image) = UserContent::image_base64(PNG, Some(ImageMediaType::PNG), None)
    else {
        unreachable!()
    };
    let message = Message::Assistant(AssistantMessage::new(vec![
        AssistantContent::Reasoning(rig_core::message::Reasoning::new("private reasoning")),
        AssistantContent::text("Complete public answer"),
        AssistantContent::Image(image),
    ]));
    let source = ConversationData::from_message(
        chrono::Utc::now(),
        0,
        "child-run",
        message,
        None,
        true,
        None,
    );
    source
        .append_import(child.conversation_pool())
        .await
        .unwrap();
    let source = records::load_record_on(
        &mut child.read_pool().acquire().await.unwrap(),
        &source.message_id,
    )
    .await
    .unwrap();
    let result = WaitResult {
        reason: "run_finished".into(),
        agents: vec![],
        results: vec![AgentResult {
            agent_id: "child".into(),
            outcome: RunOutcome {
                run_id: "child-run".into(),
                intent: EndIntent::Completed,
                final_answer: "Complete public answer".into(),
                answer_message_ids: vec![source.id.clone()],
                steps: 1,
                cleanup_errors: vec![],
                unknown_effects: vec![],
            },
            messages: vec![source],
        }],
    };
    let output = wait_output(result).unwrap();
    let encoded = serde_json::to_string(&output).unwrap();
    assert!(!encoded.contains("private reasoning"));
    assert!(
        output
            .result()
            .iter()
            .any(|c| matches!(c, rig_core::message::ToolResultContent::Image(_)))
    );
    let call = ToolCall::from_wire(
        "wait-call",
        ToolFunction::new(ToolName::new("agent").unwrap(), json!({"action":"wait"})),
    );
    let call_id = call.id.clone();
    ConversationData::from_message(
        chrono::Utc::now(),
        0,
        "parent-run",
        Message::Assistant(AssistantMessage::new(vec![AssistantContent::ToolCall(
            call,
        )])),
        None,
        false,
        None,
    )
    .append_import(parent.conversation_pool())
    .await
    .unwrap();
    let reply = Message::User {
        content: vec![UserContent::ToolResult(ToolResult {
            call: call_id,
            name: ToolName::new("agent").unwrap(),
            content: output.result(),
            is_error: false,
        })],
    };
    let reply = ConversationData::from_message(
        chrono::Utc::now(),
        0,
        "parent-run",
        reply,
        None,
        false,
        None,
    );
    reply
        .append_import(parent.conversation_pool())
        .await
        .unwrap();
    child.close_pools().await;
    std::fs::remove_dir_all(child.root()).unwrap();
    let restored: RecordedMessage = records::load_record_on(
        &mut parent.read_pool().acquire().await.unwrap(),
        &reply.message_id,
    )
    .await
    .unwrap();
    let Message::User { content } = restored.message else {
        panic!("expected tool feedback")
    };
    let UserContent::ToolResult(result) = &content[0] else {
        panic!("expected typed result")
    };
    let image = result
        .content
        .iter()
        .find_map(|part| {
            if let rig_core::message::ToolResultContent::Image(image) = part {
                Some(image)
            } else {
                None
            }
        })
        .unwrap();
    let rig_core::message::DocumentSourceKind::Url(url) = &image.data else {
        panic!("expected managed file")
    };
    let path = url::Url::parse(url).unwrap().to_file_path().unwrap();
    assert!(path.starts_with(parent.root()));
    use base64::Engine;
    assert_eq!(
        crate::input::read_media_url(url).await.unwrap(),
        base64::engine::general_purpose::STANDARD
            .decode(PNG)
            .unwrap()
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM message_file_refs WHERE message_id=?")
            .bind(reply.message_id)
            .fetch_one(parent.read_pool())
            .await
            .unwrap(),
        1
    );
}
