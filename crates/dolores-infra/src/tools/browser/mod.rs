//! A host-supplied browser capability. Window APIs stay in the desktop host;
//! the canonical resource and tool instance are inherited by descendant scopes.
mod contract;
mod registry;
mod screenshot;
pub use registry::{BrowserRegistry, BrowserState};
#[cfg(test)]
mod tests;

use super::{
    Invocation, Tool, ToolError, ToolExecutor, ToolMetadata, ToolOutput, ToolSchema, resource::*,
};
use async_trait::async_trait;
pub use contract::{BrowserRequest, SUPPORTED_ACTIONS};
pub use dolores_browser::{BrowserError, Operation};
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

pub const NAME: &str = "browser";

#[async_trait]
pub trait BrowserHost: Send + Sync + 'static {
    /// Create an isolated root session. Creating a session does not open a window.
    async fn open(
        &self,
        profile: PathBuf,
        cancellation: CancellationToken,
        changed: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Arc<dyn BrowserSession>, BrowserError>;
}

#[async_trait]
pub trait BrowserSession: Send + Sync + 'static {
    /// Whether the root's browser window exists, including while hidden.
    fn is_open(&self) -> bool;
    /// Native page count, without evaluating page scripts or starting the browser.
    fn page_count(&self) -> usize;
    /// Reveal an existing page, or open an empty one if all pages were closed.
    async fn show(&self) -> Result<(), BrowserError>;
    /// Close the window and its pages. The root resource remains reusable.
    async fn close_window(&self) -> Result<(), BrowserError>;
    /// A return value settles locally owned work. Never detach a dispatched action
    /// when a caller cancels; unconfirmed effects must be outcome_unknown.
    async fn execute(
        &self,
        request: BrowserRequest,
        cancellation: CancellationToken,
    ) -> Result<Value, BrowserError>;
    async fn close(&self, deadline: Instant) -> Result<(), BrowserError>;
}

struct BrowserResource {
    host: Option<Arc<dyn BrowserHost>>,
    profile: PathBuf,
    live: Arc<Mutex<Option<Weak<dyn BrowserSession>>>>,
    changed: Arc<dyn Fn() + Send + Sync>,
}
#[async_trait]
impl ResourceSpec for BrowserResource {
    type State = Arc<dyn BrowserSession>;
    async fn start(&self, context: &StartContext) -> anyhow::Result<Self::State> {
        let host = self.host.as_ref().ok_or_else(|| {
            anyhow::anyhow!("The embedding host does not provide a WebView browser")
        })?;
        let session = host
            .open(
                self.profile.clone(),
                context.cancellation.clone(),
                self.changed.clone(),
            )
            .await?;
        *self.live.lock().unwrap() = Some(Arc::downgrade(&session));
        Ok(session)
    }
    async fn close(&self, state: Self::State, context: &ShutdownContext) -> anyhow::Result<()> {
        let result = state.close(context.deadline).await;
        self.live.lock().unwrap().take();
        (self.changed)();
        Ok(result?)
    }
}

pub fn make(host: Option<Arc<dyn BrowserHost>>, profile: PathBuf) -> Tool {
    make_control(host, profile, Arc::new(|| {})).0
}

fn make_control(
    host: Option<Arc<dyn BrowserHost>>,
    profile: PathBuf,
    changed: Arc<dyn Fn() + Send + Sync>,
) -> (Tool, Arc<BrowserControl>) {
    let mut metadata = ToolMetadata::new(catalog_schema(), "browser");
    metadata.emoji = "🌐";
    metadata.available = host.is_some();
    let live = Arc::new(Mutex::new(None));
    let resource = ResourceHandle::new(
        "browser",
        BrowserResource {
            host,
            profile,
            live: live.clone(),
            changed,
        },
    );
    let control = Arc::new(BrowserControl {
        resource: resource.clone(),
        live,
    });
    let tool = Tool::client(
        metadata,
        BrowserTool {
            control: control.clone(),
        },
    )
    .with_resource(&resource);
    (tool, control)
}

struct BrowserControl {
    resource: ResourceHandle<BrowserResource>,
    live: Arc<Mutex<Option<Weak<dyn BrowserSession>>>>,
}
impl BrowserControl {
    fn is_open(&self) -> bool {
        self.live
            .lock()
            .unwrap()
            .as_ref()
            .and_then(Weak::upgrade)
            .is_some_and(|session| session.is_open())
    }
    fn page_count(&self) -> usize {
        self.live
            .lock()
            .unwrap()
            .as_ref()
            .and_then(Weak::upgrade)
            .map_or(0, |session| session.page_count())
    }
    async fn show(&self) -> anyhow::Result<()> {
        // The lease participates in root shutdown. The caller supervises this
        // future even if an HTTP client disconnects while the window is opening.
        self.resource.lease().await?.show().await?;
        Ok(())
    }
    async fn close_window(&self) -> anyhow::Result<()> {
        self.resource.lease().await?.close_window().await?;
        Ok(())
    }
}
struct BrowserTool {
    control: Arc<BrowserControl>,
}
#[async_trait]
impl ToolExecutor for BrowserTool {
    fn required_capabilities(&self, args: &Value) -> crate::model::ModelCapabilities {
        use crate::model::{ModelCapabilities, ModelModality};
        if args.pointer("/operation/action").and_then(Value::as_str) == Some("screenshot") {
            ModelCapabilities::with_input_modality(ModelModality::Image)
        } else {
            ModelCapabilities::default()
        }
    }
    async fn execute(&self, args: Value, call: &Invocation) -> Result<ToolOutput, ToolError> {
        let mut request: BrowserRequest =
            serde_json::from_value(args).map_err(|error| ToolError::InvalidArgs {
                tool: NAME.into(),
                message: error.to_string(),
            })?;
        request.validate().map_err(tool_error)?;
        // Export belongs to the local caller, not to the WebView protocol.
        let destination = request
            .path
            .take()
            .map(|path| call.workspace_root.join(path));
        let screenshot = matches!(request.operation, Operation::Screenshot { .. });
        call.progress(&format!("browser:{}", request.operation.action()));
        let value = call
            .resource(&self.control.resource)?
            .execute(request, call.stop_requested.clone().unwrap_or_default())
            .await
            .map_err(tool_error)?;
        if screenshot {
            screenshot::output(value, destination).await
        } else {
            Ok(ToolOutput::Json(value))
        }
    }
}
fn tool_error(error: BrowserError) -> ToolError {
    if error.code == "outcome_unknown" {
        ToolError::OutcomeUnknown(error.message)
    } else {
        ToolError::ExecutionFailed {
            tool: NAME.into(),
            message: error.to_string(),
        }
    }
}

pub fn catalog_schema() -> ToolSchema {
    ToolSchema {
        name: NAME.into(),
        description: "Control a built-in WebView browser without browser extensions or MCP setup. Use operation={action:new_tab,url:https://...} to open a page, tabs to list pages, use activate_tab to select one and close_tab to close one. Page actions accept an optional tabId: omit it to target the active tab at dispatch, or specify one to operate on a background tab without switching. tabs returns activeTabId and each tab's active flag. An invalid explicit tabId fails without falling back; with no active tab, create or activate one first. new_tab active=true selects the new tab; active=false keeps the current selection. All pages share one native window per root session. It stays hidden in the background until the user reveals it from the session browser button. active and activate_tab only select the displayed tab; they do not show the window. Page popups are disabled, so open new pages explicitly. Each action remains bound to its resolved tab even if the user switches tabs while it runs. Use snapshot for a compact text overview (format=json for structured nodes); query to find text, regex, roles/names or CSS within an optional scope; read to obtain paginated text/markdown/article/table/links/form content from a ref or selector. Observations include document/revision, sourceTruncated and nextCursor; stale_cursor means restart that observation. compact=false expands snapshot lists/tables. For a complete snapshot, use since=revision with the same scope/options to request a delta; mode=full requires replacing the baseline. Prefer this text workflow. For canvas/images or visual layout, screenshot returns the target page's viewport as PNG image content directly visible to a vision-capable model, including while its window is hidden. Optional top-level path saves the same PNG to a local file: relative paths resolve from the caller workspace, absolute paths are accepted, parent directories are created, and existing files are replaced. The result includes the saved absolute path and still returns image content. path is only supported for screenshot. Requires image input support; fullPage=true is unsupported. Captures at most 16 million pixels and 8 MiB of PNG data. References survive while their original DOM nodes survive; take a fresh snapshot after navigation. click/fill/type/press/check/select/hover/drag use DOM events, not trusted OS input. evaluate runs a JavaScript expression with await support, awaits Promise results, and can modify page state. Locators accept CSS, @refs, text=Loading... (normalized case-insensitive substring), and text=\"Loading...\" (exact, case-sensitive); prefer query plus a ref for ambiguous targets. wait polls visible/hidden/attached/detached across all matches: hidden/detached require all matches to disappear/be hidden. Both top-level timeoutMs and operation.timeoutMs on wait are supported (100..120000 ms); the wait-specific value overrides the request budget. Browser state and login data are isolated per root session; child agents share that same browser resource. Close pages explicitly with close_tab. Closing the last page keeps the browser window alive; the user can close the whole browser from the session icon context menu, then reopen it without unloading the agent. Does not provide CDP, network interception, PDF or cross-origin iframe control; use the external browser MCP for those capabilities. Never automatically repeat an action after outcome_unknown; inspect tabs and page state before deciding what to do next.".into(),
        parameters: contract::schema(), strict: None,
    }
}
