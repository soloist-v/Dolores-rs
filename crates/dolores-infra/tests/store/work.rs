use super::*;

#[tokio::test]
async fn result_is_durable_once_and_late_result_cannot_edit_conversation() {
    let mut f = fixture().await;
    let (run, _) = active(&mut f).await;
    let work = planned(&mut f, run).await;
    let worker = f.writer.work_writer(work.id).await.unwrap();
    worker.dispatching().await.unwrap();
    commit(
        &mut f.writer,
        vec![SessionChange::Finish {
            id: run,
            status: RunStatus::Stopped,
        }],
    )
    .await;
    let before = f.writer.snapshot().await.unwrap();
    let terminal = worker.settle(answer()).await.unwrap();
    assert_eq!(terminal, worker.settle(answer()).await.unwrap());
    assert!(matches!(
        worker
            .settle(WorkOutcome::ExternalOutcomeUnknown {
                evidence: "cannot replace a known result".into()
            })
            .await,
        Err(CommitError::Conflict(_))
    ));
    assert_eq!(
        f.writer.snapshot().await.unwrap().data.conversation,
        before.data.conversation
    );
    let saved = f.store.work(work.id).await.unwrap();
    let WorkOutcome::Model { response, complete } = saved.data.outcome.unwrap() else {
        panic!("wrong result type")
    };
    assert!(complete);
    assert_eq!(response.raw["opaque"]["signature"], "do not decode");
    assert_eq!(response.origin.provider.as_str(), "openai");
    close(f).await;
}

#[tokio::test]
async fn a_retry_cannot_change_the_fixed_model_request() {
    let mut f = fixture().await;
    let (run, _) = active(&mut f).await;
    let mut work = planned(&mut f, run).await;
    work.id = InvocationId::new();
    if let WorkSpec::Model { request, .. } = &mut work.spec {
        request.model = Some("different model".into());
    }
    let revision = f.writer.snapshot().await.unwrap().data.revision;
    assert!(matches!(
        f.writer
            .commit(SessionTransaction {
                expected_revision: revision,
                command: None,
                changes: vec![SessionChange::PlanWork(work)]
            })
            .await,
        Err(CommitError::Conflict(_))
    ));
    close(f).await;
}

#[tokio::test]
async fn recovery_marks_only_old_dispatched_work_unknown_and_never_reissues_it() {
    let mut f = fixture().await;
    let (run, boot) = active(&mut f).await;
    let work = planned(&mut f, run).await;
    let worker = f.writer.work_writer(work.id).await.unwrap();
    worker.dispatching().await.unwrap();
    f.store.recover(boot).await.unwrap();
    assert_eq!(
        f.store.work(work.id).await.unwrap().data.phase,
        WorkPhase::Dispatching
    );
    f.store.recover(HostBootId::new()).await.unwrap();
    let saved = f.store.work(work.id).await.unwrap().data;
    assert!(matches!(
        saved.outcome,
        Some(WorkOutcome::ExternalOutcomeUnknown { .. })
    ));
    assert!(worker.dispatching().await.is_err());
    close(f).await;
}

#[tokio::test]
async fn only_the_correct_session_can_issue_a_work_commit_capability() {
    let mut f = fixture().await;
    let (run, _) = active(&mut f).await;
    let work = planned(&mut f, run).await;
    let mut other = f.session.clone();
    other.id = SessionId::new();
    other.branch = BranchId::new();
    f.store
        .create_session(other.clone(), command("other session"))
        .await
        .unwrap();
    let other_writer = f.store.session_writer(other.id).unwrap();
    assert!(matches!(
        other_writer.work_writer(work.id).await,
        Err(CommitError::Conflict(_))
    ));
    drop(other_writer);
    close(f).await;
}

#[tokio::test]
async fn database_prevents_two_active_runs_even_if_a_caller_violates_the_state_machine() {
    let mut f = fixture().await;
    let (_first, boot) = active(&mut f).await;
    let second = RunId::new();
    commit(
        &mut f.writer,
        vec![SessionChange::Enqueue {
            id: second,
            input: vec![UserContent::Text(Text::new("second"))],
        }],
    )
    .await;
    let before = f.writer.snapshot().await.unwrap();
    assert!(
        f.writer
            .commit(SessionTransaction {
                expected_revision: before.data.revision,
                command: None,
                changes: vec![SessionChange::Activate { id: second, boot }]
            })
            .await
            .is_err()
    );
    let after = f.writer.snapshot().await.unwrap();
    assert_eq!(before.version, after.version);
    assert_eq!(
        after
            .data
            .runs
            .iter()
            .filter(|run| run.status == RunStatus::Active)
            .count(),
        1
    );
    assert_eq!(
        after
            .data
            .runs
            .iter()
            .find(|run| run.id == second)
            .unwrap()
            .status,
        RunStatus::Queued
    );
    close(f).await;
}

#[tokio::test]
async fn queued_inputs_survive_recovery_but_unstarted_work_is_not_misreported_as_executed() {
    let mut f = fixture().await;
    let (run, _) = active(&mut f).await;
    let work = planned(&mut f, run).await;
    let queued = RunId::new();
    commit(
        &mut f.writer,
        vec![SessionChange::Enqueue {
            id: queued,
            input: vec![UserContent::Text(Text::new("queued"))],
        }],
    )
    .await;
    f.store.recover(HostBootId::new()).await.unwrap();
    assert!(matches!(
        f.store.work(work.id).await.unwrap().data.outcome,
        Some(WorkOutcome::NotExecuted { .. })
    ));
    let queued_after = f.writer.snapshot().await.unwrap().data.runs;
    assert_eq!(queued_after.len(), 1);
    assert_eq!(queued_after[0].id, queued);
    assert_eq!(queued_after[0].status, RunStatus::Queued);
    close(f).await;
}

#[tokio::test]
async fn queued_run_cannot_answer_without_starting_and_deleted_session_cannot_accept_work() {
    let mut f = fixture().await;
    let run = RunId::new();
    commit(
        &mut f.writer,
        vec![SessionChange::Enqueue {
            id: run,
            input: vec![UserContent::Text(Text::new("waiting"))],
        }],
    )
    .await;
    let before = f.writer.snapshot().await.unwrap();
    assert!(matches!(
        f.writer
            .commit(SessionTransaction {
                expected_revision: before.data.revision,
                command: None,
                changes: vec![SessionChange::Finish {
                    id: run,
                    status: RunStatus::Answered
                }]
            })
            .await,
        Err(CommitError::Conflict(_))
    ));
    assert_eq!(f.store.version().await.unwrap(), before.version);
    assert!(matches!(
        f.writer
            .commit(SessionTransaction {
                expected_revision: before.data.revision,
                command: None,
                changes: vec![
                    SessionChange::Tombstone,
                    SessionChange::Enqueue {
                        id: RunId::new(),
                        input: vec![UserContent::Text(Text::new("after deletion"))]
                    }
                ]
            })
            .await,
        Err(CommitError::Invalid(_))
    ));
    let worker_run = active(&mut f).await.0;
    let work = planned(&mut f, worker_run).await;
    let worker = f.writer.work_writer(work.id).await.unwrap();
    worker.dispatching().await.unwrap();
    let before_deletion = f.store.version().await.unwrap();
    commit(&mut f.writer, vec![SessionChange::Tombstone]).await;
    let deletion = f.store.outbox(before_deletion, 10).await.unwrap();
    assert!(
        deletion.data[0]
            .keys
            .contains(&Invalidation::Run { id: run })
    );
    assert!(
        deletion.data[0]
            .keys
            .contains(&Invalidation::Run { id: worker_run })
    );
    assert!(f.store.sessions(None, 200).await.unwrap().data.is_empty());
    assert!(f.writer.snapshot().await.unwrap().data.deleted);
    // Audit settlement survives deletion; it cannot resurrect the session/history.
    worker.settle(answer()).await.unwrap();
    assert!(matches!(
        f.writer
            .commit(SessionTransaction {
                expected_revision: f.writer.snapshot().await.unwrap().data.revision,
                command: None,
                changes: vec![SessionChange::Rename {
                    name: "resurrect".into()
                }]
            })
            .await,
        Err(CommitError::Conflict(_))
    ));
    close(f).await;
}
