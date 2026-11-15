use super::*;
use crate::{
    database::model::AgentKind,
    model::{ApiProtocol, ModelCapabilities, ModelProfile, create_completion_model},
    storage::SessionStore,
    tools::{Scope, ToolRuntimeOwner},
};
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::time::Duration;

const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a6XkAAAAASUVORK5CYII=";

#[derive(Default)]
struct Host {
    opens: AtomicUsize,
    closes: AtomicUsize,
    calls: std::sync::Mutex<Vec<String>>,
    window_open: std::sync::atomic::AtomicBool,
}
#[async_trait]
impl BrowserHost for Arc<Host> {
    async fn open(
        &self,
        _: PathBuf,
        _: CancellationToken,
        _: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Arc<dyn BrowserSession>, BrowserError> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        Ok(Arc::new(self.clone()))
    }
}
#[async_trait]
impl BrowserSession for Arc<Host> {
    fn is_open(&self) -> bool {
        self.window_open.load(Ordering::SeqCst)
    }
    fn page_count(&self) -> usize {
        usize::from(self.is_open())
    }
    async fn show(&self) -> Result<(), BrowserError> {
        self.calls.lock().unwrap().push("show".into());
        self.window_open.store(true, Ordering::SeqCst);
        Ok(())
    }
    async fn close_window(&self) -> Result<(), BrowserError> {
        self.window_open.store(false, Ordering::SeqCst);
        Ok(())
    }
    async fn execute(
        &self,
        request: BrowserRequest,
        _: CancellationToken,
    ) -> Result<Value, BrowserError> {
        self.calls.lock().unwrap().push(request.operation.action());
        if matches!(request.operation, Operation::Screenshot { .. }) {
            return Ok(
                json!({"data":PNG,"mimeType":"image/png","width":1,"height":1,"tabId":"tab","fullPage":false}),
            );
        }
        Ok(json!({"tabs":[]}))
    }
    async fn close(&self, _: Instant) -> Result<(), BrowserError> {
        self.closes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[tokio::test]
async fn screenshots_are_image_results_and_text_models_keep_dom_tools_without_starting_capture() {
    use crate::model::ModelModality;
    use rig_core::message::{DocumentSourceKind, ToolResultContent};
    let temp = tempfile::tempdir().unwrap();
    let store = SessionStore::open("capture-root".into(), temp.path(), None)
        .await
        .unwrap();
    let host = Arc::new(Host::default());
    let tool = Arc::new(make(
        Some(Arc::new(host.clone())),
        temp.path().join("profile"),
    ));
    let scope = Scope::root(store, vec![tool]).unwrap();
    let model = create_completion_model(
        ApiProtocol::OpenAiResponses,
        "https://api.openai.com/v1",
        "fixture",
        "fixture",
    )
    .unwrap();
    let mut profile = ModelProfile::new(
        "fixture".into(),
        ModelCapabilities::default(),
        None,
        None,
        4,
        0.0,
        0,
        json!({}),
    )
    .unwrap();
    let args =
        json!({"tabId":"tab","operation":{"action":"screenshot"},"path":"screenshots/page.png"});
    let mut call = Invocation::for_tool(NAME);
    call.scope = scope.clone();
    call.workspace_root = temp.path().to_path_buf();
    let plan = scope.prepare(&profile, &model).unwrap();
    assert!(plan.declarations().iter().any(|d| d.name.as_str() == NAME));
    let error = plan
        .dispatch(NAME, call.clone(), args.clone())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("model capabilities"));
    assert_eq!(
        host.opens.load(Ordering::SeqCst),
        0,
        "unsupported images must be refused before acquiring the browser"
    );
    assert!(!temp.path().join("screenshots").exists());
    plan.dispatch(NAME, call.clone(), json!({"operation":{"action":"tabs"}}))
        .await
        .unwrap();
    profile.capabilities = ModelCapabilities::with_input_modality(ModelModality::Image);
    let image_plan = scope.prepare(&profile, &model).unwrap();
    call.invocation_id = uuid::Uuid::now_v7().to_string();
    let output = tokio::time::timeout(
        Duration::from_secs(5),
        image_plan.dispatch(NAME, call.clone(), args),
    )
    .await
    .unwrap()
    .unwrap();
    let parts = output.result();
    assert_eq!(parts.len(), 2);
    assert!(
        matches!(&parts[0],ToolResultContent::Json{value} if value.get("data").is_none() && value["width"]==1)
    );
    assert!(
        matches!(&parts[1],ToolResultContent::Image(image) if image.data==DocumentSourceKind::Base64(PNG.into()))
    );
    let saved = temp.path().join("screenshots/page.png");
    assert_eq!(
        std::fs::read(&saved).unwrap(),
        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, PNG).unwrap()
    );
    assert!(
        matches!(&parts[0],ToolResultContent::Json{value} if value["path"] == saved.to_string_lossy().as_ref())
    );
    let outside = tempfile::tempdir().unwrap();
    let absolute = outside.path().join("absolute.png");
    std::fs::write(&absolute, "previous contents").unwrap();
    call.invocation_id = uuid::Uuid::now_v7().to_string();
    let output = image_plan
        .dispatch(
            NAME,
            call.clone(),
            json!({"operation":{"action":"screenshot"},"path":absolute}),
        )
        .await
        .unwrap();
    assert!(matches!(&output.result()[1], ToolResultContent::Image(_)));
    assert_eq!(
        std::fs::read(&absolute).unwrap(),
        std::fs::read(saved).unwrap()
    );
    call.invocation_id = uuid::Uuid::now_v7().to_string();
    let output = image_plan
        .dispatch(NAME, call, json!({"operation":{"action":"screenshot"}}))
        .await
        .unwrap();
    assert!(
        matches!(&output.result()[0],ToolResultContent::Json{value} if value.get("path").is_none())
    );
    assert_eq!(host.opens.load(Ordering::SeqCst), 1);
    assert!(
        ToolRuntimeOwner::new(scope.domain.clone())
            .shutdown(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
}

#[tokio::test]
async fn malformed_or_oversized_screenshots_cannot_become_image_results() {
    let shot = json!({"data":PNG,"mimeType":"image/png","width":1,"height":1});
    assert!(screenshot::output(shot.clone(), None).await.is_ok());
    for (field, value) in [
        ("mimeType", json!("text/plain")),
        ("data", json!("invalid")),
        ("width", json!(2)),
        ("height", json!(0)),
    ] {
        let mut invalid = shot.clone();
        invalid[field] = value;
        assert!(screenshot::output(invalid, None).await.is_err());
    }
    let mut oversized = shot;
    oversized["data"] =
        json!("A".repeat(dolores_browser::SCREENSHOT_MAX_BYTES.div_ceil(3) * 4 + 1));
    assert!(screenshot::output(oversized, None).await.is_err());
}

#[tokio::test]
async fn screenshot_export_failures_leave_existing_files_and_invalid_images_do_not_create_directories()
 {
    let temp = tempfile::tempdir().unwrap();
    let blocked = temp.path().join("blocked");
    std::fs::write(&blocked, "keep").unwrap();
    let shot = json!({"data":PNG,"mimeType":"image/png","width":1,"height":1});
    assert!(
        screenshot::output(shot.clone(), Some(blocked.join("page.png")))
            .await
            .is_err()
    );
    assert_eq!(std::fs::read_to_string(blocked).unwrap(), "keep");
    assert!(
        screenshot::output(shot.clone(), Some(temp.path().to_path_buf()))
            .await
            .is_err()
    );
    assert_eq!(
        std::fs::read_dir(temp.path()).unwrap().count(),
        1,
        "temporary files must be cleaned after failed publication"
    );
    let mut invalid = shot;
    invalid["data"] = json!("invalid");
    assert!(
        screenshot::output(invalid, Some(temp.path().join("never-created/page.png")))
            .await
            .is_err()
    );
    assert!(!temp.path().join("never-created").exists());
}

#[test]
fn screenshot_path_is_optional_and_rejected_for_other_actions() {
    for value in [
        json!({"operation":{"action":"tabs"},"path":"page.png"}),
        json!({"operation":{"action":"screenshot"},"path":" "}),
        json!({"operation":{"action":"screenshot"},"path":"a\0b"}),
    ] {
        assert!(
            serde_json::from_value::<BrowserRequest>(value)
                .unwrap()
                .validate()
                .is_err()
        );
    }
    let schema = contract::schema();
    assert!(
        schema["properties"]["path"]["description"]
            .as_str()
            .unwrap()
            .contains("screenshot")
    );
    assert!(
        !schema["required"]
            .as_array()
            .unwrap()
            .contains(&json!("path"))
    );
}
#[tokio::test]
async fn descendants_share_the_browser_instance_and_only_the_root_closes_it() {
    let temp = tempfile::tempdir().unwrap();
    let store = SessionStore::open("browser-root".into(), temp.path(), None)
        .await
        .unwrap();
    let host = Arc::new(Host::default());
    let registry = BrowserRegistry::new(Some(Arc::new(host.clone())));
    let tool = Arc::new(
        registry
            .tool("browser-root", temp.path().join("profile"))
            .unwrap(),
    );
    assert!(!registry.state("browser-root").open);
    assert_eq!(
        host.opens.load(Ordering::SeqCst),
        0,
        "status must not start resources"
    );
    let parent = Scope::root(store, vec![tool.clone()]).unwrap();
    let child = parent
        .fork(
            parent.session().unwrap().create_subsession().await.unwrap(),
            AgentKind::Sub,
            &[],
        )
        .unwrap();
    assert!(Arc::ptr_eq(
        &tool,
        &child.view.lock().get_cloned(NAME).unwrap()
    ));
    // The product entry point starts the same resource later leased by both
    // tools, rather than creating a second browser outside root supervision.
    assert!(registry.show("browser-root").await.unwrap().open);
    assert!(
        registry
            .tool("browser-root", temp.path().join("duplicate"))
            .is_err()
    );
    let profile = ModelProfile::new(
        "fixture".into(),
        ModelCapabilities::default(),
        None,
        None,
        4,
        0.0,
        0,
        json!({}),
    )
    .unwrap();
    let model = create_completion_model(
        ApiProtocol::OpenAiResponses,
        "https://api.openai.com/v1",
        "fixture",
        "fixture",
    )
    .unwrap();
    for scope in [&parent, &child] {
        let mut call = Invocation::for_tool(NAME);
        call.scope = scope.clone();
        scope
            .prepare(&profile, &model)
            .unwrap()
            .dispatch(NAME, call, json!({"operation":{"action":"tabs"}}))
            .await
            .unwrap();
    }
    child.cancel();
    assert_eq!(host.opens.load(Ordering::SeqCst), 1);
    assert_eq!(host.closes.load(Ordering::SeqCst), 0);
    assert_eq!(host.calls.lock().unwrap().len(), 3);
    assert!(!registry.close_window("browser-root").await.unwrap().open);
    assert!(registry.show("browser-root").await.unwrap().open);
    assert_eq!(
        host.opens.load(Ordering::SeqCst),
        1,
        "window close and reopen must reuse the same root resource"
    );
    assert!(
        ToolRuntimeOwner::new(parent.domain.clone())
            .shutdown(Instant::now() + Duration::from_secs(2))
            .await
            .complete
    );
    assert_eq!(host.closes.load(Ordering::SeqCst), 1);
    assert!(!registry.state("browser-root").open);
    assert!(
        registry.show("browser-root").await.is_err(),
        "closed resources cannot reopen"
    );
    assert!(!registry.state("another-root").open);
    assert!(
        registry
            .tool("browser-root", temp.path().join("profile"))
            .is_ok(),
        "a completely shut down root can be loaded again even while an old handle is observed"
    );
}
#[test]
fn schema_only_advertises_implemented_actions_and_requests_are_closed_and_bounded() {
    let schema = contract::schema();
    let operation = &schema["$defs"]["Operation"];
    let variants = operation["oneOf"].as_array().unwrap();
    assert_eq!(variants.len(), SUPPORTED_ACTIONS.len());
    for action in ["cdp", "pdf", "intercept", "upload", "frames"] {
        assert!(
            !variants
                .iter()
                .any(|variant| variant["properties"]["action"]["const"] == action)
        );
    }
    for value in [
        json!({"operation":{"action":"new_tab","url":"file:///etc/passwd"}}),
        json!({"operation":{"action":"new_tab","url":"javascript:alert(1)"}}),
        json!({"tabId":"tab", "operation":{"action":"screenshot","fullPage":true}}),
        json!({"operation":{"action":"tabs"},"timeoutMs":120001}),
    ] {
        assert!(
            serde_json::from_value::<BrowserRequest>(value)
                .unwrap()
                .validate()
                .is_err()
        );
    }
    assert!(
        serde_json::from_value::<BrowserRequest>(
            json!({"operation":{"action":"tabs"},"script":"unexpected"})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<BrowserRequest>(
            json!({"operation":{"action":"new_tab","url":"https://example.com"}})
        )
        .unwrap()
        .validate()
        .is_ok()
    );
    assert!(!make(None, PathBuf::new()).metadata.available);
    assert!(matches!(
        tool_error(BrowserError::unknown()),
        ToolError::OutcomeUnknown(_)
    ));
    let shot = variants
        .iter()
        .find(|v| v["properties"]["action"]["const"] == "screenshot")
        .unwrap();
    assert_eq!(shot["properties"]["fullPage"]["const"], false);
    assert!(
        serde_json::from_value::<BrowserRequest>(
            json!({"tabId":"tab","operation":{"action":"screenshot"}})
        )
        .unwrap()
        .validate()
        .is_ok()
    );
}

#[test]
fn active_tab_defaults_and_wait_deadlines_are_explicit_in_the_contract() {
    for action in ["snapshot", "screenshot", "close_tab", "activate_tab"] {
        let request: BrowserRequest =
            serde_json::from_value(json!({"operation":{"action":action}})).unwrap();
        request.validate().unwrap();
        assert!(request.tab_id.is_none());
    }
    for timeout in [None, Some(15_000)] {
        let mut value = json!({"tabId":"tab", "timeoutMs":20_000,"operation":{"action":"wait","locator":"text=Loading...","state":"hidden"}});
        if let Some(timeout) = timeout {
            value["operation"]["timeoutMs"] = json!(timeout);
        }
        let request: BrowserRequest = serde_json::from_value(value).unwrap();
        request.validate().unwrap();
        assert_eq!(request.effective_timeout_ms(), timeout.unwrap_or(20_000));
    }
    for value in [
        json!({"tabId":" ","operation":{"action":"snapshot"}}),
        json!({"operation":{"action":"wait"}}),
        json!({"operation":{"action":"wait","locator":"text="}}),
        json!({"operation":{"action":"wait","text":" "}}),
        json!({"operation":{"action":"wait","locator":"body","timeoutMs":99}}),
        json!({"operation":{"action":"wait","locator":"body","timeoutMs":120001}}),
    ] {
        assert!(
            serde_json::from_value::<BrowserRequest>(value)
                .unwrap()
                .validate()
                .is_err()
        );
    }
    let schema = contract::schema();
    assert!(
        !schema["required"]
            .as_array()
            .unwrap()
            .contains(&json!("tabId"))
    );
    let wait = schema["$defs"]["Operation"]["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["properties"]["action"]["const"] == "wait")
        .unwrap();
    assert_eq!(wait["properties"]["timeoutMs"]["minimum"], 100);
    assert!(
        wait["properties"]["locator"]["description"]
            .as_str()
            .unwrap()
            .contains("text=Loading...")
    );
}
