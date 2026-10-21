use dolores_core::{commit::*, identity::*};
use dolores_infra::store::{SessionWriter, Store, command_fingerprint};
use rig_core::{
    completion::{CompletionRequest, CompletionResponse, FinishReason, Usage},
    conversation::Conversation,
    message::{AssistantContent, Message, Origin, Text, UserContent},
};
use std::time::Duration;

struct Fixture {
    store: Store,
    writer: SessionWriter,
    session: NewSession,
    temp: tempfile::TempDir,
}
fn command(value: &str) -> Command {
    Command {
        principal: "device:test".into(),
        id: CommandId::new(),
        fingerprint: command_fingerprint(&value).unwrap(),
    }
}
async fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(temp.path()).await.unwrap();
    let project = Project {
        id: ProjectId::new(),
        name: "project".into(),
        workspace: None,
    };
    store
        .create_project(project.clone(), command("create project"))
        .await
        .unwrap();
    let session = NewSession {
        id: SessionId::new(),
        project: project.id,
        parent: None,
        name: "session".into(),
        workspace: temp.path().to_path_buf(),
        branch: BranchId::new(),
    };
    store
        .create_session(session.clone(), command("create session"))
        .await
        .unwrap();
    let writer = store.session_writer(session.id).unwrap();
    Fixture {
        store,
        writer,
        session,
        temp,
    }
}
async fn close(fixture: Fixture) {
    drop(fixture.writer);
    fixture
        .store
        .shutdown_until(tokio::time::Instant::now() + Duration::from_secs(5))
        .await
        .unwrap();
    drop(fixture.store);
    drop(fixture.temp);
}
async fn commit(writer: &mut SessionWriter, changes: Vec<SessionChange>) -> CommitReceipt {
    let revision = writer.snapshot().await.unwrap().data.revision;
    writer
        .commit(SessionTransaction {
            expected_revision: revision,
            command: None,
            changes,
        })
        .await
        .unwrap()
}
async fn active(fixture: &mut Fixture) -> (RunId, HostBootId) {
    let run = RunId::new();
    let boot = HostBootId::new();
    let input = vec![UserContent::Text(Text::new("question"))];
    let mut conversation = Conversation::new();
    conversation.push(Message::User {
        content: input.clone(),
    });
    commit(
        &mut fixture.writer,
        vec![
            SessionChange::Enqueue { id: run, input },
            SessionChange::Activate { id: run, boot },
            SessionChange::Edit(ConversationEdit {
                expected: ContextVersion {
                    branch: fixture.session.branch,
                    revision: 0,
                },
                run,
                changes: conversation.take_unsaved(),
                observations: vec![],
            }),
        ],
    )
    .await;
    (run, boot)
}
async fn planned(fixture: &mut Fixture, run: RunId) -> WorkRecord {
    let snapshot = fixture.writer.snapshot().await.unwrap().data;
    let request = CompletionRequest::new(Message::user("question"));
    let work = WorkRecord {
        id: InvocationId::new(),
        session: fixture.session.id,
        run,
        context: snapshot.context,
        spec: WorkSpec::Model {
            step: StepId::new(),
            request: Box::new(request),
        },
        phase: WorkPhase::Planned,
        outcome: None,
    };
    commit(
        &mut fixture.writer,
        vec![SessionChange::PlanWork(work.clone())],
    )
    .await;
    work
}
fn answer() -> WorkOutcome {
    WorkOutcome::Model {
        response: Box::new(
            CompletionResponse::new(
                vec![AssistantContent::Text(Text::new("answer"))],
                Usage::default(),
                Origin::new("openai.responses", "openai", "test"),
                serde_json::json!({"opaque": {"signature": "do not decode"}}),
            )
            .with_finish_reason(FinishReason::Stop),
        ),
        complete: true,
    }
}

#[path = "store/actors.rs"]
mod actors;
#[path = "store/artifacts.rs"]
mod artifacts;
#[path = "store/codec.rs"]
mod codec;
#[path = "store/commands.rs"]
mod commands;
#[path = "store/conversation.rs"]
mod conversation;
#[path = "store/notifications.rs"]
mod notifications;
#[path = "store/ownership.rs"]
mod ownership;
#[path = "store/work.rs"]
mod work;
