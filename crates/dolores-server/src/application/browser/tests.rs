use super::*;
use dolores_infra::{
    database::model::{AgentKind, ModelData, ProviderData},
    domain::request::CreateSessionReq,
    model::{ApiProtocol, ModelCapabilities},
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Host {
    opens: AtomicUsize,
}
struct Session {
    pages: AtomicUsize,
    changed: Arc<dyn Fn() + Send + Sync>,
}
#[async_trait::async_trait]
impl crate::BrowserHost for Host {
    async fn open(
        &self,
        _: PathBuf,
        _: CancellationToken,
        changed: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Arc<dyn crate::BrowserSession>, dolores_infra::tools::browser::BrowserError> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        Ok(Arc::new(Session {
            pages: AtomicUsize::new(0),
            changed,
        }))
    }
}
#[async_trait::async_trait]
impl crate::BrowserSession for Session {
    fn is_open(&self) -> bool {
        self.page_count() > 0
    }
    fn page_count(&self) -> usize {
        self.pages.load(Ordering::SeqCst)
    }
    async fn show(&self) -> Result<(), dolores_infra::tools::browser::BrowserError> {
        self.pages.store(1, Ordering::SeqCst);
        (self.changed)();
        Ok(())
    }
    async fn close_window(&self) -> Result<(), dolores_infra::tools::browser::BrowserError> {
        self.pages.store(0, Ordering::SeqCst);
        (self.changed)();
        Ok(())
    }
    async fn execute(
        &self,
        _: crate::BrowserRequest,
        _: CancellationToken,
    ) -> Result<Value, dolores_infra::tools::browser::BrowserError> {
        Ok(json!({}))
    }
    async fn close(
        &self,
        _: tokio::time::Instant,
    ) -> Result<(), dolores_infra::tools::browser::BrowserError> {
        self.pages.store(0, Ordering::SeqCst);
        (self.changed)();
        Ok(())
    }
}

#[tokio::test]
async fn parent_and_descendant_entry_points_share_one_root_and_independent_sessions_stay_isolated()
{
    let temp = tempfile::tempdir().unwrap();
    let host = Arc::new(Host::default());
    let service = CoreService::with_browser(temp.path(), &[], Some(host.clone()))
        .await
        .unwrap();
    service
        .upsert_provider(ProviderData {
            id: "provider".into(),
            name: "fixture".into(),
            icon_data: vec![],
            icon_media_type: String::new(),
            base_url: "http://127.0.0.1:9".into(),
            key: "fixture".into(),
            api_protocol: ApiProtocol::OpenAiResponses,
        })
        .await
        .unwrap();
    service
        .upsert_model(ModelData {
            id: "model".into(),
            provider_id: "provider".into(),
            name: "fixture".into(),
            api_model: "fixture".into(),
            api_protocol: ApiProtocol::OpenAiResponses,
            capabilities: ModelCapabilities::default(),
            is_default: true,
            max_retries: 0,
            max_context_tokens: None,
            max_completion_tokens: None,
            max_parallel_tool_calls: 2,
            temperature: 0.0,
            additional_params_schema: json!({}),
            default_additional_params: json!({}),
        })
        .await
        .unwrap();
    let create = || CreateSessionReq {
        input_source: None,
user_input: None,
        workspace_dir: None,
        session_context: None,
    };
    let first = service.create_session(create()).await.unwrap().session;
    let second = service.create_session(create()).await.unwrap().session;
    let mut child = first.clone();
    child.id = "child".into();
    child.parent_id = Some(first.id.clone());
    child.agent_kind = AgentKind::Sub;
    child
        .upsert(service.ctx.data_home().db_pool())
        .await
        .unwrap();
    let mut grandchild = child.clone();
    grandchild.id = "grandchild".into();
    grandchild.parent_id = Some(child.id.clone());
    grandchild
        .upsert(service.ctx.data_home().db_pool())
        .await
        .unwrap();

    assert!(!service.session_browser_state(&first.id).await.unwrap().open);
    assert!(
        !service
            .session_browser_state(&grandchild.id)
            .await
            .unwrap()
            .open
    );
    assert_eq!(
        host.opens.load(Ordering::SeqCst),
        0,
        "status must be a passive query"
    );
    let (parent, descendant) = tokio::join!(
        service.show_session_browser(&first.id),
        service.show_session_browser(&grandchild.id)
    );
    assert!(parent.unwrap().open);
    let descendant = descendant.unwrap();
    assert_eq!(descendant.root_session_id, first.id);
    assert_eq!(descendant.page_count, 1);
    assert_eq!(host.opens.load(Ordering::SeqCst), 1);
    assert!(
        !service
            .session_browser_state(&second.id)
            .await
            .unwrap()
            .open
    );
    assert_eq!(
        service
            .show_session_browser(&second.id)
            .await
            .unwrap()
            .root_session_id,
        second.id
    );
    assert_eq!(host.opens.load(Ordering::SeqCst), 2);
    assert!(
        !service
            .close_session_browser(&grandchild.id)
            .await
            .unwrap()
            .open
    );
    assert!(!service.session_browser_state(&first.id).await.unwrap().open);
    assert!(
        service
            .session_browser_state(&second.id)
            .await
            .unwrap()
            .open
    );
    assert!(service.show_session_browser(&child.id).await.unwrap().open);
    assert_eq!(
        host.opens.load(Ordering::SeqCst),
        2,
        "closing a window must preserve the reusable root resource"
    );
    service.ctx.agent_manager().stop(&first.id).await.unwrap();
    assert!(
        !service
            .session_browser_state(&grandchild.id)
            .await
            .unwrap()
            .open
    );
    assert!(
        service
            .session_browser_state(&second.id)
            .await
            .unwrap()
            .open
    );
    // The UI may reload an idle root without submitting a model turn.
    assert!(service.show_session_browser(&child.id).await.unwrap().open);
    assert_eq!(host.opens.load(Ordering::SeqCst), 3);
    assert!(service.ctx.agent_manager().stop_all().await.is_empty());
    assert!(
        service
            .session_browser_state("does-not-exist")
            .await
            .is_err()
    );
}
