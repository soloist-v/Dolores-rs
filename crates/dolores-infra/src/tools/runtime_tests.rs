use super::resource::*;
use super::*;
use crate::{
    database::model::AgentKind,
    model::{ApiProtocol, ModelCapabilities, ModelProfile, create_completion_model},
    storage::SessionStore,
};
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::Semaphore,
    time::{Instant, timeout},
};

#[derive(Clone)]
struct Driver {
    starts: Arc<AtomicUsize>,
    closes: Arc<AtomicUsize>,
    started: Arc<Semaphore>,
    start_gate: Arc<Semaphore>,
    closing: Arc<Semaphore>,
    close_gate: Arc<Semaphore>,
    fail: bool,
    panic: bool,
}
impl Driver {
    fn new() -> Self {
        Self {
            starts: Arc::default(),
            closes: Arc::default(),
            started: Arc::new(Semaphore::new(0)),
            start_gate: Arc::new(Semaphore::new(0)),
            closing: Arc::new(Semaphore::new(0)),
            close_gate: Arc::new(Semaphore::new(1)),
            fail: false,
            panic: false,
        }
    }
}
#[async_trait::async_trait]
impl ResourceSpec for Driver {
    type State = usize;
    async fn start(&self, _: &StartContext) -> anyhow::Result<usize> {
        self.starts.fetch_add(1, Ordering::SeqCst);
        self.started.add_permits(1);
        self.start_gate.acquire().await?.forget();
        assert!(!self.panic, "controlled startup panic");
        if self.fail {
            anyhow::bail!("controlled startup error")
        }
        Ok(42)
    }
    async fn close(&self, state: usize, _: &ShutdownContext) -> anyhow::Result<()> {
        assert_eq!(state, 42);
        self.closes.fetch_add(1, Ordering::SeqCst);
        self.closing.add_permits(1);
        self.close_gate.acquire().await?.forget();
        Ok(())
    }
}
async fn signal(semaphore: &Semaphore) {
    timeout(Duration::from_secs(3), semaphore.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
}
async fn scope(tools: Vec<Arc<Tool>>) -> (tempfile::TempDir, Arc<Scope>, ToolRuntimeOwner) {
    let tmp = tempfile::tempdir().unwrap();
    let session = SessionStore::open("root".into(), tmp.path(), None)
        .await
        .unwrap();
    let scope = Scope::root(session, tools).unwrap();
    let owner = ToolRuntimeOwner::new(scope.domain.clone());
    (tmp, scope, owner)
}
fn invocation(scope: &Arc<Scope>, name: &str) -> Invocation {
    let mut call = Invocation::for_tool(name);
    call.scope = scope.clone();
    call.agent_id = scope.id.clone();
    call.run_id = "test-run".into();
    call
}
fn function(name: &str) -> Tool {
    Tool::function(
        name,
        "test typed function",
        |_: serde_json::Value, call: Invocation| async move { Ok(ToolOutput::Text(call.agent_id)) },
    )
}
fn profile() -> ModelProfile {
    ModelProfile::new(
        "model".into(),
        ModelCapabilities::default(),
        None,
        None,
        4,
        0.0,
        0,
        json!({}),
    )
    .unwrap()
}
fn target() -> crate::model::RigCompletionModel {
    create_completion_model(
        ApiProtocol::OpenAiResponses,
        "https://api.openai.com/v1",
        "test",
        "gpt-4.1",
    )
    .unwrap()
}

#[tokio::test]
async fn fork_and_recovery_share_objects_but_not_view_edits_or_callers() {
    let tool = Arc::new(function("identity"));
    let (_tmp, parent, owner) = scope(vec![tool.clone()]).await;
    let child = parent
        .fork(
            parent.session().unwrap().create_subsession().await.unwrap(),
            AgentKind::Sub,
            &[],
        )
        .unwrap();
    let recovery = child
        .fork(
            child.session().unwrap().create_subsession().await.unwrap(),
            AgentKind::Recovery,
            &[],
        )
        .unwrap();
    for scope in [&parent, &child, &recovery] {
        assert!(Arc::ptr_eq(
            &tool,
            &scope.view.lock().get_cloned("identity").unwrap()
        ));
    }
    let plan = child.prepare(&profile(), &target()).unwrap();
    child.view.lock().remove("identity");
    assert!(parent.view.lock().get("identity").is_some());
    assert!(recovery.view.lock().get("identity").is_some());
    assert!(
        child
            .prepare(&profile(), &target())
            .unwrap()
            .get("identity")
            .is_none()
    );
    let output = plan
        .dispatch("identity", invocation(&child, "identity"), json!({}))
        .await
        .unwrap();
    assert!(matches!(output, ToolOutput::Text(id) if id == child.id));
    assert!(
        parent
            .domain
            .register(&[Arc::new(function("identity"))])
            .is_err()
    );
    assert!(
        owner
            .shutdown(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
    assert!(
        parent
            .fork(
                parent.session().unwrap().create_subsession().await.unwrap(),
                AgentKind::Sub,
                &[]
            )
            .is_err()
    );
}

#[tokio::test]
async fn settled_unknown_outcome_preserves_history_and_shared_runtime() {
    let driver = Driver::new();
    driver.start_gate.add_permits(1);
    let resource = ResourceHandle::new("shared", driver.clone());
    let uncertain = Tool::function("uncertain", "Unconfirmed external action", {
        let resource = resource.clone();
        move |_: serde_json::Value, call: Invocation| {
            let resource = resource.clone();
            async move {
                assert_eq!(*call.resource(&resource)?, 42);
                Err(ToolError::OutcomeUnknown("inspect before repeating".into()))
            }
        }
    })
    .with_resource(&resource);
    let inspect = Arc::new(function("inspect").with_resource(&resource));
    let (_tmp, root, owner) = scope(vec![Arc::new(uncertain), inspect.clone()]).await;
    let child = root
        .fork(
            root.session().unwrap().create_subsession().await.unwrap(),
            AgentKind::Sub,
            &[],
        )
        .unwrap();
    let plan = root.prepare(&profile(), &target()).unwrap();
    let request_id = plan.id().to_owned();
    let mut call = invocation(&root, "uncertain");
    call.tool_call_id = "unconfirmed-call".into();
    let error = plan
        .dispatch("uncertain", call, json!({}))
        .await
        .unwrap_err();
    assert!(matches!(
        error.downcast_ref::<ToolError>(),
        Some(ToolError::OutcomeUnknown(_))
    ));
    let record = crate::database::model::ToolInvocationData::find_for_call(
        root.session().unwrap().conversation_pool(),
        &request_id,
        "unconfirmed-call",
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(record.work.phase, "external_outcome_unknown");
    assert!(record.work.settled_at.is_some());
    assert!(
        record
            .outcome
            .unwrap_err()
            .contains("inspect before repeating")
    );
    assert!(root.runtime_state().active.is_empty());
    assert_eq!(root.runtime_state().phase, "open");
    for scope in [&root, &child] {
        let plan = scope.prepare(&profile(), &target()).unwrap();
        assert!(Arc::ptr_eq(plan.get("inspect").unwrap(), &inspect));
        assert!(
            plan.dispatch("inspect", invocation(scope, "inspect"), json!({}))
                .await
                .is_ok()
        );
    }
    assert!(
        owner
            .shutdown(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
    assert_eq!(driver.starts.load(Ordering::SeqCst), 1);
    assert_eq!(driver.closes.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn unknown_settlement_does_not_reopen_a_draining_runtime() {
    let driver = Driver::new();
    driver.start_gate.add_permits(1);
    let resource = ResourceHandle::new("shared", driver.clone());
    let entered = Arc::new(Semaphore::new(0));
    let finish = Arc::new(Semaphore::new(0));
    let tool = Tool::function("uncertain", "Delayed unconfirmed action", {
        let entered = entered.clone();
        let finish = finish.clone();
        move |_: serde_json::Value, _: Invocation| {
            let entered = entered.clone();
            let finish = finish.clone();
            async move {
                entered.add_permits(1);
                finish.acquire().await.unwrap().forget();
                Err(ToolError::OutcomeUnknown(
                    "unconfirmed after stopping".into(),
                ))
            }
        }
    })
    .with_resource(&resource);
    let (_tmp, root, owner) = scope(vec![Arc::new(tool)]).await;
    let plan = root.prepare(&profile(), &target()).unwrap();
    let call = invocation(&root, "uncertain");
    let worker = tokio::spawn(async move { plan.dispatch("uncertain", call, json!({})).await });
    signal(&entered).await;
    assert!(
        !owner
            .shutdown(Instant::now() + Duration::from_millis(5))
            .await
            .complete
    );
    assert!(root.prepare(&profile(), &target()).is_err());
    assert_eq!(root.runtime_state().active.len(), 1);
    assert_eq!(driver.closes.load(Ordering::SeqCst), 0);
    finish.add_permits(1);
    assert!(worker.await.unwrap().is_err());
    assert!(root.prepare(&profile(), &target()).is_err());
    assert!(
        owner
            .shutdown(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
    assert_eq!(root.runtime_state().phase, "closed");
    assert_eq!(driver.closes.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn one_start_survives_waiter_cancellation_and_close_waits_for_leases() {
    let driver = Driver::new();
    let resource = ResourceHandle::new("shared", driver.clone());
    let (_tmp, root, owner) = scope(vec![Arc::new(
        function("resource").with_resource(&resource),
    )])
    .await;
    let first = tokio::spawn({
        let resource = resource.clone();
        async move { resource.lease().await }
    });
    signal(&driver.started).await;
    first.abort();
    let _ = first.await;
    let second = tokio::spawn({
        let resource = resource.clone();
        async move { resource.lease().await }
    });
    driver.start_gate.add_permits(1);
    let lease = second.await.unwrap().unwrap();
    assert_eq!(*lease, 42);
    let report = owner
        .shutdown(Instant::now() + Duration::from_millis(5))
        .await;
    assert!(!report.complete);
    assert_eq!(driver.closes.load(Ordering::SeqCst), 0);
    drop(lease);
    assert!(
        owner
            .shutdown(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
    assert_eq!(driver.starts.load(Ordering::SeqCst), 1);
    assert_eq!(driver.closes.load(Ordering::SeqCst), 1);
    assert!(resource.lease().await.is_err());
    assert!(
        owner
            .shutdown(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
    assert_eq!(driver.closes.load(Ordering::SeqCst), 1);
    assert_eq!(root.runtime_state().phase, "closed");
}

#[tokio::test]
async fn cancellation_waits_for_actual_settlement_and_keeps_worker_supervision() {
    let driver = Driver::new();
    driver.start_gate.add_permits(1);
    let resource = ResourceHandle::new("shared", driver.clone());
    let entered = Arc::new(Semaphore::new(0));
    let finish = Arc::new(Semaphore::new(0));
    let tool = Tool::function("slow", "slow resource operation", {
        let entered = entered.clone();
        let finish = finish.clone();
        let resource = resource.clone();
        move |_: serde_json::Value, call: Invocation| {
            let entered = entered.clone();
            let finish = finish.clone();
            let resource = resource.clone();
            async move {
                assert_eq!(*call.resource(&resource)?, 42);
                entered.add_permits(1);
                finish.acquire().await.unwrap().forget();
                Ok(ToolOutput::Text("settled".into()))
            }
        }
    })
    .with_resource(&resource);
    let (_tmp, root, owner) = scope(vec![Arc::new(tool)]).await;
    let plan = root.prepare(&profile(), &target()).unwrap();
    let cancel = tokio_util::sync::CancellationToken::new();
    let mut call = invocation(&root, "slow");
    call.tool_call_id = "slow-wire-call".into();
    let invocation_id = call.invocation_id.clone();
    let request_id = plan.id().to_owned();
    call.stop_requested = Some(cancel.clone());
    let observer = tokio::spawn(async move { plan.dispatch("slow", call, json!({})).await });
    signal(&entered).await;
    cancel.cancel();
    assert!(!observer.is_finished());
    assert_eq!(root.runtime_state().active.len(), 1);
    let report = owner
        .shutdown(Instant::now() + Duration::from_millis(5))
        .await;
    assert!(!report.complete);
    assert_eq!(driver.closes.load(Ordering::SeqCst), 0);
    finish.add_permits(1);
    assert!(observer.await.unwrap().is_ok());
    assert!(
        owner
            .shutdown(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
    assert_eq!(driver.closes.load(Ordering::SeqCst), 1);
    let record = crate::database::model::ToolInvocationData::find_for_call(
        root.session().unwrap().conversation_pool(),
        &request_id,
        "slow-wire-call",
    )
    .await
    .unwrap()
    .expect("late worker result must survive the observer");
    assert_eq!(record.work.invocation_id, invocation_id);
    assert_eq!(record.work.scope_id, root.id);
    assert!(record.work.started_at.is_some());
    assert!(record.work.settled_at.is_some());
    assert!(matches!(record.outcome, Ok(ToolOutput::Text(text)) if text == "settled"));
}

#[tokio::test]
async fn revoke_after_resource_wait_is_checked_before_external_execution() {
    let driver = Driver::new();
    let resource = ResourceHandle::new("start", driver.clone());
    let executed = Arc::new(AtomicUsize::new(0));
    let tool = Tool::function("revocable", "test", {
        let executed = executed.clone();
        move |_: serde_json::Value, _: Invocation| {
            let executed = executed.clone();
            async move {
                executed.fetch_add(1, Ordering::SeqCst);
                Ok(ToolOutput::Text("bad".into()))
            }
        }
    })
    .with_resource(&resource);
    let (_tmp, root, owner) = scope(vec![Arc::new(tool)]).await;
    let plan = root.prepare(&profile(), &target()).unwrap();
    let call = invocation(&root, "revocable");
    let run = tokio::spawn(async move { plan.dispatch("revocable", call, json!({})).await });
    signal(&driver.started).await;
    root.revoke("revocable");
    driver.start_gate.add_permits(1);
    assert!(run.await.unwrap().is_err());
    assert_eq!(executed.load(Ordering::SeqCst), 0);
    assert!(
        owner
            .shutdown(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
}

#[tokio::test]
async fn failures_and_panics_wake_all_start_waiters() {
    for panic in [false, true] {
        let mut driver = Driver::new();
        driver.fail = !panic;
        driver.panic = panic;
        let resource = ResourceHandle::new("failure", driver.clone());
        let (_tmp, _root, owner) =
            scope(vec![Arc::new(function("failure").with_resource(&resource))]).await;
        let a = tokio::spawn({
            let resource = resource.clone();
            async move { resource.lease().await }
        });
        let b = tokio::spawn({
            let resource = resource.clone();
            async move { resource.lease().await }
        });
        signal(&driver.started).await;
        driver.start_gate.add_permits(1);
        assert!(
            timeout(Duration::from_secs(2), a)
                .await
                .unwrap()
                .unwrap()
                .is_err()
        );
        assert!(
            timeout(Duration::from_secs(2), b)
                .await
                .unwrap()
                .unwrap()
                .is_err()
        );
        assert_eq!(driver.starts.load(Ordering::SeqCst), 1);
        assert!(
            owner
                .shutdown(Instant::now() + Duration::from_secs(2))
                .await
                .complete
        );
        assert_eq!(driver.closes.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test]
async fn shutdown_waits_for_close_hook_and_query_never_starts_resources() {
    let driver = Driver::new();
    driver.start_gate.add_permits(1);
    driver.close_gate.forget_permits(1);
    let resource = ResourceHandle::new("close", driver.clone());
    let (_tmp, root, owner) =
        scope(vec![Arc::new(function("close").with_resource(&resource))]).await;
    assert_eq!(root.runtime_state().resources[0].phase, "dormant");
    assert_eq!(driver.starts.load(Ordering::SeqCst), 0);
    drop(resource.lease().await.unwrap());
    assert!(
        !owner
            .shutdown(Instant::now() + Duration::from_millis(5))
            .await
            .complete
    );
    signal(&driver.closing).await;
    assert_eq!(root.runtime_state().resources[0].phase, "closing");
    driver.close_gate.add_permits(1);
    assert!(
        owner
            .shutdown(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
}

#[tokio::test]
async fn provider_execution_never_enters_client_dispatch_and_auto_has_one_search() {
    use crate::model::tools::SearchMode;
    let provider = Tool::provider(
        ToolMetadata::new(
            ToolSchema {
                name: "provider_web_search".into(),
                description: "search".into(),
                parameters: json!({}),
                strict: None,
            },
            "search",
        ),
        ProviderCapability::WebSearch { options: json!({}) },
    );
    let (_tmp, root, owner) =
        scope(vec![Arc::new(provider), Arc::new(function("websearch"))]).await;
    let mut profile = profile();
    profile.capabilities.web_search = SearchMode::Auto;
    let before = root.runtime_state().revision;
    let plan = root.prepare(&profile, &target()).unwrap();
    let prepared = root.runtime_state().revision;
    assert!(
        prepared > before,
        "availability changes must invalidate state queries"
    );
    root.prepare(&profile, &target()).unwrap();
    assert_eq!(
        root.runtime_state().revision,
        prepared,
        "identical preparation must not emit redundant changes"
    );
    assert_eq!(plan.provider_declarations().len(), 1);
    assert!(plan.get("websearch").is_none());
    assert!(
        plan.dispatch(
            "provider_web_search",
            invocation(&root, "provider_web_search"),
            json!({})
        )
        .await
        .is_err()
    );
    let compatible = crate::model::create_completion_model(
        ApiProtocol::OpenAiResponses,
        "https://example.com/v1",
        "test",
        "model",
    )
    .unwrap();
    let plan = root.prepare(&profile, &compatible).unwrap();
    assert!(plan.provider_declarations().is_empty());
    assert!(plan.get("websearch").is_some());
    profile.capabilities.web_search = SearchMode::Native;
    assert!(root.prepare(&profile, &compatible).is_err());
    profile.capabilities.web_search = SearchMode::Auto;
    root.revoke("provider_web_search");
    let plan = root.prepare(&profile, &target()).unwrap();
    assert!(plan.provider_declarations().is_empty());
    assert!(plan.get("websearch").is_some());
    assert!(
        owner
            .shutdown(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
}

#[tokio::test]
async fn aliases_cannot_bypass_snapshot_and_hidden_names_keep_their_identity() {
    let mut tool = function("canonical");
    tool.metadata.aliases = &["old_name"];
    let tool = Arc::new(tool);
    let (_tmp, root, owner) = scope(vec![tool.clone()]).await;
    assert!(Arc::ptr_eq(
        &tool,
        &root.view.lock().get_cloned("old_name").unwrap()
    ));
    let plan = root.prepare(&profile(), &target()).unwrap();
    let child = root
        .fork(
            root.session().unwrap().create_subsession().await.unwrap(),
            AgentKind::Sub,
            &[],
        )
        .unwrap();
    assert!(
        plan.dispatch("canonical", invocation(&child, "canonical"), json!({}))
            .await
            .is_err()
    );
    assert!(
        plan.dispatch("old_name", invocation(&root, "old_name"), json!({}))
            .await
            .is_err()
    );
    root.view.lock().disable("canonical");
    assert!(
        root.view
            .lock()
            .register_shared(Arc::new(function("canonical")))
            .is_err()
    );
    let mut conflicting = function("different");
    conflicting.metadata.aliases = &["canonical"];
    assert!(root.domain.register(&[Arc::new(conflicting)]).is_err());
    root.revoke("canonical");
    let mut forged = invocation(&root, "allowed_fake_name");
    forged.agent_id = "fake-agent".into();
    assert!(plan.dispatch("canonical", forged, json!({})).await.is_err());
    assert!(
        owner
            .shutdown(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
}

#[tokio::test]
async fn tool_views_share_instances_and_leave_agent_capacity_to_the_core_runtime() {
    let (_tmp, root, owner) = scope(vec![Arc::new(function("inherited"))]).await;
    let mut current = root.clone();
    for _ in 0..3 {
        current = current
            .fork(
                current
                    .session()
                    .unwrap()
                    .create_subsession()
                    .await
                    .unwrap(),
                AgentKind::Sub,
                &[],
            )
            .unwrap();
    }
    assert_eq!(current.depth,3);
    assert!(Arc::ptr_eq(&root.tools()[0], &current.tools()[0]));
    assert!(
        owner
            .shutdown(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
}

#[tokio::test]
async fn provider_authorization_is_checked_at_the_same_commit_as_request_start() {
    let (_tmp, root, owner) = scope(vec![Arc::new(function("capability"))]).await;
    let call = invocation(&root, "model_request");
    let ticket = root.domain.admit(&call).unwrap();
    root.revoke("capability");
    assert!(
        root.domain
            .begin_authorized(&ticket, &call, std::iter::once("capability"))
            .is_err()
    );
    drop(ticket);
    assert!(
        owner
            .shutdown(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
}

#[tokio::test]
async fn leases_are_bound_to_the_resource_object_as_well_as_id_and_type() {
    let driver = Driver::new();
    driver.start_gate.add_permits(1);
    let resource = ResourceHandle::new("same-id", driver.clone());
    let impostor = ResourceHandle::new("same-id", driver.clone());
    let (_tmp, root, owner) = scope(vec![Arc::new(
        function("original").with_resource(&resource),
    )])
    .await;
    let lease = resource.managed().acquire_erased().await.unwrap();
    assert_eq!(lease.get(&resource), Some(&42));
    assert!(lease.get(&impostor).is_none());
    assert!(
        root.domain
            .register(&[Arc::new(function("impostor").with_resource(&impostor))])
            .is_err()
    );
    drop(lease);
    assert!(
        owner
            .shutdown(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
}

#[tokio::test]
async fn cleanup_panic_stays_an_incomplete_report_and_is_not_retried() {
    struct FailingClose(Arc<AtomicUsize>);
    #[async_trait::async_trait]
    impl ResourceSpec for FailingClose {
        type State = ();
        async fn start(&self, _: &StartContext) -> anyhow::Result<()> {
            Ok(())
        }
        async fn close(&self, _: (), _: &ShutdownContext) -> anyhow::Result<()> {
            self.0.fetch_add(1, Ordering::SeqCst);
            panic!("controlled cleanup panic")
        }
    }
    let closes = Arc::new(AtomicUsize::new(0));
    let resource = ResourceHandle::new("bad-close", FailingClose(closes.clone()));
    let (_tmp, root, owner) =
        scope(vec![Arc::new(function("cleanup").with_resource(&resource))]).await;
    drop(resource.lease().await.unwrap());
    for _ in 0..2 {
        let report = owner
            .shutdown(Instant::now() + Duration::from_secs(2))
            .await;
        assert!(!report.complete);
        assert!(report.errors[0].contains("cleanup panicked"));
    }
    assert_eq!(closes.load(Ordering::SeqCst), 1);
    assert!(!root.runtime_state().shutdown.unwrap().complete);
}

#[tokio::test]
async fn root_shutdown_signals_resource_startup_cancellation_and_joins_it() {
    struct Starting(Arc<Semaphore>);
    #[async_trait::async_trait]
    impl ResourceSpec for Starting {
        type State = ();
        async fn start(&self, context: &StartContext) -> anyhow::Result<()> {
            self.0.add_permits(1);
            context.cancellation.cancelled().await;
            anyhow::bail!("startup cancelled")
        }
        async fn close(&self, _: (), _: &ShutdownContext) -> anyhow::Result<()> {
            panic!("failed startup has no resource to close")
        }
    }
    let entered = Arc::new(Semaphore::new(0));
    let resource = ResourceHandle::new("cancellable-start", Starting(entered.clone()));
    let (_tmp, _root, owner) =
        scope(vec![Arc::new(function("waiting").with_resource(&resource))]).await;
    let waiter = tokio::spawn({
        let resource = resource.clone();
        async move { resource.lease().await }
    });
    signal(&entered).await;
    let report = owner
        .shutdown(Instant::now() + Duration::from_secs(2))
        .await;
    assert!(report.complete);
    assert!(waiter.await.unwrap().is_err());
}
