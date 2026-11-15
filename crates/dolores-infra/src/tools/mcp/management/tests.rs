use super::*;
use crate::{
    config::ConfigTemplateContext,
    database::model::{AgentKind, SessionData, SessionStatus, Table, WorkspaceKind},
    model::{ApiProtocol, ModelCapabilities, ModelProfile, create_completion_model},
    storage::DataHome,
    tools::{Scope, ToolRuntimeOwner},
};
use serde_json::json;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::time::{Instant, timeout};

#[test]
fn command_fixture() {
    match std::env::var("DOLORES_MCP_FIXTURE").as_deref() {
        Ok("wait") => {
            std::thread::sleep(Duration::from_millis(500));
            println!("verified after waiting");
        }
        Ok("fail") => panic!("intentional MCP failure"),
        _ => println!("verified MCP output"),
    }
}
struct Harness {
    _temp: tempfile::TempDir,
    home: DataHome,
    workspace: PathBuf,
    scope: Arc<Scope>,
    owner: ToolRuntimeOwner,
}
async fn new_scope(home: &DataHome, workspace: &std::path::Path) -> (Arc<Scope>, ToolRuntimeOwner) {
    let session = home.create_session().await.unwrap();
    let now = chrono::Utc::now();
    SessionData {
        id: session.session_id().into(),
        name: "MCP test".into(),
        agent_kind: AgentKind::Main,
        parent_id: None,
        current_model_id: None,
        project_id: crate::database::model::DEFAULT_PROJECT_ID.into(),
        workspace_path: workspace.to_string_lossy().into(),
        workspace_kind: WorkspaceKind::External,
        session_dir: session.root().to_string_lossy().into(),
        status: SessionStatus::Ready,
        extra_data: Default::default(),
        conversation_path: session.conversation_db().to_string_lossy().into(),
        latest_usage_json: None,
        created_at: now,
        updated_at: now,
    }
    .upsert(home.db_pool())
    .await
    .unwrap();
    crate::session::resource::upsert_rule(
        home.db_pool(),
        session.session_id(),
        crate::session::resource::SessionResourceKind::McpServer,
        "*",
        crate::session::resource::SessionRuleEffect::Include,
    )
    .await
    .unwrap();
    let context = ConfigTemplateContext {
        runtime_dir: home.root().join("runtimes"),
        exe_dir: home.root().into(),
        data_home: home.root().into(),
        mcp_servers_dir: home.mcp_servers_dir().into(),
        session_dir: session.root().into(),
        workspace: workspace.into(),
    };
    let runtime = McpRuntime::default();
    let manager = McpManager::new(vec![], context, home.db_pool().clone()).unwrap();
    let mut tools = vec![Arc::new(
        McpManagement::new(manager, runtime.clone()).into_tool(),
    )];
    tools.extend(
        crate::tools::mcp::create_mcp_resource_tools(runtime)
            .into_iter()
            .map(Arc::new),
    );
    let scope = Scope::root(session, tools).unwrap();
    let owner = ToolRuntimeOwner::new(scope.domain.clone());
    (scope, owner)
}
async fn harness() -> Harness {
    let temp = tempfile::tempdir().unwrap();
    let home = DataHome::open(temp.path().join("data")).await.unwrap();
    let workspace = temp.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let (scope, owner) = new_scope(&home, &workspace).await;
    Harness {
        _temp: temp,
        home,
        workspace,
        scope,
        owner,
    }
}
fn profile() -> ModelProfile {
    ModelProfile::new(
        "fixture".into(),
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
fn plan(scope: &Arc<Scope>) -> crate::tools::RequestPlan {
    scope
        .prepare(
            &profile(),
            &create_completion_model(
                ApiProtocol::OpenAiResponses,
                "https://example.com/v1",
                "fixture",
                "fixture",
            )
            .unwrap(),
        )
        .unwrap()
}
fn call(scope: &Arc<Scope>, name: &str) -> Invocation {
    let mut call = Invocation::for_tool(name);
    call.scope = scope.clone();
    call.agent_id = scope.id.clone();
    call.run_id = "test-run".into();
    call.private_dir = scope.session().unwrap().private_dir().clone();
    call
}
async fn execute(scope: &Arc<Scope>, name: &str, args: Value) -> anyhow::Result<ToolOutput> {
    plan(scope).dispatch(name, call(scope, name), args).await
}
async fn mcp(scope: &Arc<Scope>, args: Value) -> anyhow::Result<Value> {
    match execute(scope, NAME, args).await? {
        ToolOutput::Json(value) => Ok(value),
        other => panic!("unexpected output: {other:?}"),
    }
}
fn register(id: &str, mode: &str) -> Value {
    json!({"action":"register","id":id,"name":"Same human name","description":"MCP fixture","tags":["fixture"],"server":{"type":"command","config":{
    "program":std::env::current_exe().unwrap(),"env":{"DOLORES_MCP_FIXTURE":mode},"tools":[
        {"name":"echo","description":"Echo fixture","readonly":true,"command_path":["--exact","tools::mcp::management::tests::command_fixture","--nocapture"],"input_schema":{"type":"object","properties":{}}}
    ]}}})
}
async fn resources(scope: &Arc<Scope>, count: usize) {
    timeout(Duration::from_secs(5), async {
        loop {
            if scope.runtime_state().resources.len() == count {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}
async fn shutdown(h: &Harness) {
    assert!(
        h.owner
            .shutdown(Instant::now() + Duration::from_secs(5))
            .await
            .complete
    );
}

#[tokio::test]
async fn temporary_registration_requires_real_verification_and_explicit_persist_without_rebinding()
{
    let h = harness().await;
    let frozen_before = plan(&h.scope);
    let registered = mcp(&h.scope, register("fixture", "ok")).await.unwrap();
    assert_eq!(registered["persisted"], false);
    assert!(frozen_before.get("mcp-fixture-echo").is_none());
    assert!(plan(&h.scope).get("mcp-fixture-echo").is_some());
    let revision = registered["revision"].as_str().unwrap();
    let persist = json!({"action":"persist","server_id":"fixture","revision":revision});
    assert!(
        mcp(&h.scope, persist.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("not been tested")
    );
    let configured: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM mcp_servers")
        .fetch_one(h.home.db_pool())
        .await
        .unwrap();
    let catalog: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM mcp_server_catalog")
        .fetch_one(h.home.db_pool())
        .await
        .unwrap();
    assert_eq!((configured, catalog), (0, 0));
    let canonical = h.scope.view.lock().get_cloned("mcp-fixture-echo").unwrap();
    let resource_id = h.scope.runtime_state().resources[0].id.clone();
    let output = execute(&h.scope, "mcp-fixture-echo", json!({}))
        .await
        .unwrap();
    assert!(format!("{output:?}").contains("verified MCP output"));
    assert!(
        mcp(
            &h.scope,
            json!({"action":"persist","server_id":"fixture","revision":"stale"})
        )
        .await
        .is_err()
    );
    assert_eq!(
        mcp(&h.scope, persist.clone()).await.unwrap()["persisted"],
        true
    );
    assert_eq!(mcp(&h.scope, persist).await.unwrap()["persisted"], true);
    assert!(Arc::ptr_eq(
        &canonical,
        &h.scope.view.lock().get_cloned("mcp-fixture-echo").unwrap()
    ));
    assert_eq!(h.scope.runtime_state().resources[0].id, resource_id);
    let proofs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM mcp_verifications")
        .fetch_one(h.home.db_pool())
        .await
        .unwrap();
    assert_eq!(proofs, 1);
    let (next, owner) = new_scope(&h.home, &h.workspace).await;
    assert!(
        mcp(&next, json!({"action":"list","query":"echo"}))
            .await
            .unwrap()["servers"][0]["persisted"]
            .as_bool()
            .unwrap()
    );
    assert!(next.runtime_state().resources.is_empty());
    mcp(
        &next,
        json!({"action":"persist","server_id":"fixture","revision":revision}),
    )
    .await
    .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM global_tool_catalog WHERE server_id='fixture'"
        )
        .fetch_one(h.home.db_pool())
        .await
        .unwrap(),
        1
    );
    mcp(&next, json!({"action":"load","server_id":"fixture"}))
        .await
        .unwrap();
    assert!(execute(&next, "mcp-fixture-echo", json!({})).await.is_ok());
    assert!(
        owner
            .shutdown(Instant::now() + Duration::from_secs(5))
            .await
            .complete
    );
    shutdown(&h).await;
}
#[tokio::test]
async fn parent_and_children_share_instances_and_unload_preserves_frozen_requests() {
    let h = harness().await;
    let child_before = h
        .scope
        .fork(
            h.scope
                .session()
                .unwrap()
                .create_subsession()
                .await
                .unwrap(),
            AgentKind::Sub,
            &[],
        )
        .unwrap();
    mcp(&h.scope, register("fixture", "ok")).await.unwrap();
    assert!(plan(&child_before).get("mcp-fixture-echo").is_none());
    mcp(
        &child_before,
        json!({"action":"load","server_id":"fixture"}),
    )
    .await
    .unwrap();
    let child_after = h
        .scope
        .fork(
            h.scope
                .session()
                .unwrap()
                .create_subsession()
                .await
                .unwrap(),
            AgentKind::Sub,
            &[],
        )
        .unwrap();
    let tool = h.scope.view.lock().get_cloned("mcp-fixture-echo").unwrap();
    assert!(Arc::ptr_eq(
        &tool,
        &child_after
            .view
            .lock()
            .get_cloned("mcp-fixture-echo")
            .unwrap()
    ));
    assert!(Arc::ptr_eq(
        &tool,
        &child_before
            .view
            .lock()
            .get_cloned("mcp-fixture-echo")
            .unwrap()
    ));
    let frozen = plan(&h.scope);
    mcp(&h.scope, json!({"action":"unload","server_id":"fixture"}))
        .await
        .unwrap();
    assert!(plan(&h.scope).get("mcp-fixture-echo").is_none());
    child_before.cancel();
    child_after.cancel();
    assert_eq!(h.scope.runtime_state().resources.len(), 1);
    frozen
        .dispatch(
            "mcp-fixture-echo",
            call(&h.scope, "mcp-fixture-echo"),
            json!({}),
        )
        .await
        .unwrap();
    drop(frozen);
    resources(&h.scope, 0).await;
    shutdown(&h).await;
}
#[tokio::test]
async fn unloaded_connections_release_capacity_and_failure_cannot_validate_a_definition() {
    let h = harness().await;
    for index in 0..7 {
        let id = format!("fixture{index}");
        let result = mcp(&h.scope, register(&id, "ok")).await.unwrap();
        mcp(&h.scope, json!({"action":"unload","server_id":id}))
            .await
            .unwrap();
        resources(&h.scope, 0).await;
        assert_eq!(result["persisted"], false);
    }
    let result = mcp(&h.scope, register("failed", "fail")).await.unwrap();
    assert!(
        execute(&h.scope, "mcp-failed-echo", json!({}))
            .await
            .is_err()
    );
    assert!(
        mcp(
            &h.scope,
            json!({"action":"persist","server_id":"failed","revision":result["revision"]})
        )
        .await
        .is_err()
    );
    shutdown(&h).await;
}
#[tokio::test]
async fn changed_definitions_invalidate_tests_and_saved_name_conflicts_are_not_overwritten() {
    let h = harness().await;
    let first = mcp(&h.scope, register("fixture", "ok")).await.unwrap();
    execute(&h.scope, "mcp-fixture-echo", json!({}))
        .await
        .unwrap();
    assert!(mcp(&h.scope, register("fixture", "changed")).await.is_err());
    mcp(&h.scope, json!({"action":"unload","server_id":"fixture"}))
        .await
        .unwrap();
    resources(&h.scope, 0).await;
    let second = mcp(&h.scope, register("fixture", "changed")).await.unwrap();
    assert_ne!(first["revision"], second["revision"]);
    assert!(
        mcp(
            &h.scope,
            json!({"action":"persist","server_id":"fixture","revision":second["revision"]})
        )
        .await
        .is_err()
    );
    execute(&h.scope, "mcp-fixture-echo", json!({}))
        .await
        .unwrap();
    mcp(
        &h.scope,
        json!({"action":"persist","server_id":"fixture","revision":second["revision"]}),
    )
    .await
    .unwrap();
    assert!(
        mcp(&h.scope, register("fixture", "different"))
            .await
            .is_err()
    );
    let (other, owner) = new_scope(&h.home, &h.workspace).await;
    assert!(mcp(&other, register("fixture", "other")).await.is_err());
    assert!(
        owner
            .shutdown(Instant::now() + Duration::from_secs(5))
            .await
            .complete
    );
    shutdown(&h).await;
}
#[tokio::test]
async fn dropping_a_waiter_does_not_close_a_connection_under_its_supervised_call() {
    let h = harness().await;
    mcp(&h.scope, register("fixture", "wait")).await.unwrap();
    let scope = h.scope.clone();
    let task = tokio::spawn(async move { execute(&scope, "mcp-fixture-echo", json!({})).await });
    timeout(Duration::from_secs(5), async {
        loop {
            if h.scope
                .runtime_state()
                .active
                .iter()
                .any(|w| w.tool_name == "mcp-fixture-echo" && w.phase == "running")
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    task.abort();
    let _ = task.await;
    mcp(&h.scope, json!({"action":"unload","server_id":"fixture"}))
        .await
        .unwrap();
    assert_eq!(h.scope.runtime_state().resources.len(), 1);
    resources(&h.scope, 0).await;
    shutdown(&h).await;
}

#[tokio::test]
async fn concurrent_roots_cannot_persist_over_each_other() {
    let h = harness().await;
    let (other, owner) = new_scope(&h.home, &h.workspace).await;
    let first = mcp(&h.scope, register("race", "ok")).await.unwrap();
    let second = mcp(&other, register("race", "other")).await.unwrap();
    execute(&h.scope, "mcp-race-echo", json!({})).await.unwrap();
    execute(&other, "mcp-race-echo", json!({})).await.unwrap();
    let (a, b) = tokio::join!(
        mcp(
            &h.scope,
            json!({"action":"persist","server_id":"race","revision":first["revision"]})
        ),
        mcp(
            &other,
            json!({"action":"persist","server_id":"race","revision":second["revision"]})
        )
    );
    assert_ne!(a.is_ok(), b.is_ok());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM mcp_servers")
            .fetch_one(h.home.db_pool())
            .await
            .unwrap(),
        1
    );
    assert!(
        owner
            .shutdown(Instant::now() + Duration::from_secs(5))
            .await
            .complete
    );
    shutdown(&h).await;
}

#[tokio::test]
async fn invalid_actions_and_missing_tool_names_do_not_modify_the_view() {
    let h = harness().await;
    assert!(
        mcp(&h.scope, json!({"action":"register","id":"x"}))
            .await
            .is_err()
    );
    assert!(
        mcp(
            &h.scope,
            json!({"action":"load","server_id":"none","extra":true})
        )
        .await
        .is_err()
    );
    let mut args = register("fixture", "ok");
    args["tool_names"] = json!(["missing"]);
    assert!(mcp(&h.scope, args).await.is_err());
    resources(&h.scope, 0).await;
    assert!(plan(&h.scope).get("mcp-fixture-echo").is_none());
    assert_eq!(
        mcp(&h.scope, json!({"action":"list"})).await.unwrap()["servers"][0]["persisted"],
        false
    );
    shutdown(&h).await;
}

#[tokio::test]
async fn closing_the_agent_releases_unpersisted_home_directories() {
    let h = harness().await;
    let registered = mcp(&h.scope, register("temporary", "ok")).await.unwrap();
    let path = PathBuf::from(registered["server_home"].as_str().unwrap());
    assert!(path.is_dir());
    h.scope.cancel();
    shutdown(&h).await;
    timeout(Duration::from_secs(5), async {
        while path.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}
