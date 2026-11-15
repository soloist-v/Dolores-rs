use super::{Session, cancelled, screenshot, scripts, window::BrowserWindow};
use dolores_browser::{
    Actionability, BrowserError, DomEngine, Operation, RawDocument, check_actionability, parse_key,
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use tauri::{
    Manager, Webview, WebviewUrl,
    webview::{NewWindowResponse, PageLoadEvent, WebviewBuilder},
};
use tokio::{
    sync::oneshot,
    time::{Duration, Instant, sleep, timeout_at},
};
use tokio_util::sync::CancellationToken;

pub struct Page {
    pub id: String,
    browser: Arc<BrowserWindow>,
    label: String,
    key: String,
    closed: CancellationToken,
    title: Arc<Mutex<String>>,
    session: Weak<Session>,
    finished: Arc<AtomicU64>,
    script_ready: Arc<AtomicBool>,
    engine: Mutex<DomEngine>,
}
impl Page {
    pub async fn open(
        browser: Arc<BrowserWindow>,
        profile: PathBuf,
        url: String,
        session: Weak<Session>,
    ) -> Result<Arc<Self>, BrowserError> {
        let target = url.parse().map_err(platform_error)?;
        let id = uuid::Uuid::now_v7().to_string();
        let label = format!("browser-page-{id}");
        let key = format!("__dolores_{}", uuid::Uuid::now_v7().simple());
        let closed = browser.cancellation.child_token();
        let title = Arc::new(Mutex::new(url));
        let finished = Arc::new(AtomicU64::new(0));
        let script_ready = Arc::new(AtomicBool::new(false));
        let page = Arc::new(Self {
            id,
            browser: browser.clone(),
            label: label.clone(),
            key: key.clone(),
            closed,
            title: title.clone(),
            session: session.clone(),
            finished: finished.clone(),
            script_ready: script_ready.clone(),
            engine: Mutex::new(DomEngine::default()),
        });
        // add_child synchronously waits for the UI thread; never call it on that thread.
        let view = tokio::task::spawn_blocking(move || {
            let builder = WebviewBuilder::new(
                &label,
                WebviewUrl::External("about:blank".parse().expect("blank URL")),
            )
            .focused(false)
            .auto_resize()
            .data_directory(profile.clone())
            .initialization_script(scripts::bootstrap(&key))
            .on_navigation(allowed_url)
            .on_new_window(|_, _| NewWindowResponse::Deny)
            .on_document_title_changed(move |_, value| {
                *title.lock().unwrap() = value.chars().take(160).collect();
                if let Some(session) = session.upgrade() {
                    tauri::async_runtime::spawn(async move {
                        let _ = session.refresh_menu();
                    });
                }
            })
            .on_page_load(move |_, event| {
                script_ready.store(true, Ordering::Release);
                if event.event() == PageLoadEvent::Finished {
                    finished.fetch_add(1, Ordering::Release);
                }
            });
            #[cfg(target_os = "macos")]
            let builder = {
                use sha2::{Digest, Sha256};
                let digest = Sha256::digest(profile.to_string_lossy().as_bytes());
                let mut id = [0; 16];
                id.copy_from_slice(&digest[..16]);
                builder.data_store_identifier(id)
            };
            let window = browser.native()?;
            let view = window
                .add_child(
                    builder,
                    tauri::LogicalPosition::new(0.0, 0.0),
                    browser.viewport_size()?,
                )
                .map_err(platform_error)?;
            view.hide().map_err(platform_error)?;
            Ok::<_, BrowserError>(view)
        })
        .await
        .map_err(platform_error)??;
        // WebKit's initial about:blank can commit before the load hooks exist.
        if let Err(error) = view.navigate(target) {
            page.close().await?;
            return Err(platform_error(error));
        }
        Ok(page)
    }
    fn window(&self) -> Result<Webview, BrowserError> {
        self.browser
            .app
            .get_webview(&self.label)
            .filter(|_| !self.is_closed())
            .ok_or_else(|| BrowserError::new("tab_closed", "The browser page is closed"))
    }
    pub fn is_closed(&self) -> bool {
        self.closed.is_cancelled() || self.browser.app.get_webview(&self.label).is_none()
    }
    pub fn title(&self) -> String {
        self.title.lock().unwrap().clone()
    }
    pub async fn close(&self) -> Result<(), BrowserError> {
        self.closed.cancel();
        if let Some(view) = self.browser.app.get_webview(&self.label) {
            view.close().map_err(platform_error)?;
            self.browser.settle().await?;
        }
        {
            let mut active = self.browser.active.lock().unwrap();
            if active.as_deref() == Some(&self.id) {
                active.take();
            }
        }
        (self.browser.changed)();
        if let Some(session) = self.session.upgrade() {
            let _ = session.refresh_menu();
        }
        Ok(())
    }
    pub async fn activate(&self) -> Result<Value, BrowserError> {
        self.browser.select(&self.window()?, &self.id)?;
        let _ = self
            .browser
            .native()?
            .set_title(&format!("{} — Dolores Browser", self.title()));
        if let Some(session) = self.session.upgrade() {
            let _ = session.refresh_menu();
        }
        Ok(json!({"tabId":self.id,"active":true}))
    }
    pub async fn screenshot(
        &self,
        deadline: Instant,
        cancel: CancellationToken,
    ) -> Result<Value, BrowserError> {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let info = self.ready(deadline, None, false).await?;
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let receive = screenshot::start(&self.window()?, self.browser.viewport_size()?)?;
        let result = tokio::select! {
            _ = self.closed.cancelled() => Err(BrowserError::new("tab_closed", "The page closed during screenshot capture")),
            _ = cancel.cancelled() => Err(BrowserError::new("cancelled", "Screenshot capture was cancelled; the page was closed")),
            result = timeout_at(deadline, receive) => match result {
                Ok(Ok(result)) => {
                    let bytes = result?;
                    let after = self.info(deadline).await?;
                    if after["documentId"] != info["documentId"] || after["url"] != info["url"] {
                        return Err(BrowserError::new("stale_document", "The page navigated during screenshot capture; inspect the page and capture again"));
                    }
                    return screenshot::encode(bytes, info);
                },
                _ => Err(BrowserError::new("timeout", "Screenshot capture did not complete; the page was closed")),
            },
        };
        // Join native page teardown before releasing the invocation lease. A
        // native error above has already completed and does not close the page.
        self.close().await?;
        result
    }
    async fn evaluate(
        &self,
        expression: &str,
        deadline: Instant,
        effect: bool,
    ) -> Result<Value, BrowserError> {
        // Wry/WebKitGTK queues scripts before the initial document commit,
        // but its pending-script queue does not retain evaluation callbacks.
        // PageLoad::Started maps to that commit, after the queue has drained.
        while !self.script_ready.load(Ordering::Acquire) {
            tokio::select! {
                _ = self.closed.cancelled() => {
                    self.close().await?;
                    return Err(BrowserError::new("tab_closed", "The page closed before its initial document"));
                },
                _ = tokio::time::sleep_until(deadline) => {
                    self.close().await?;
                    return Err(BrowserError::new("timeout", "The initial document did not commit; browser page was closed"));
                },
                _ = sleep(Duration::from_millis(20)) => {},
            }
        }
        let window = match self.window() {
            Ok(window) => window,
            Err(error) => {
                self.close().await?;
                return Err(if effect {
                    BrowserError::unknown()
                } else {
                    error
                });
            }
        };
        let (send, receive) = oneshot::channel();
        let reply = Mutex::new(Some(send));
        window
            .eval_with_callback(scripts::guard(expression), move |data| {
                if let Some(send) = reply.lock().unwrap().take() {
                    let _ = send.send(data);
                }
            })
            .map_err(|error| {
                if effect {
                    BrowserError::unknown()
                } else {
                    platform_error(error)
                }
            })?;
        let data = tokio::select! {
            _=self.closed.cancelled() => {
                self.close().await?;
                return Err(if effect { BrowserError::unknown() } else { BrowserError::new("tab_closed","The page closed during evaluation") });
            },
            result=timeout_at(deadline,receive) => match result {
                Ok(Ok(data)) => data,
                _ => {
                    // A lost callback is not proof that the renderer stopped. Destroy
                    // and join this page before releasing the invocation's lease.
                    self.close().await?;
                    return Err(if effect { BrowserError::unknown() } else { BrowserError::new("timeout","Browser evaluation timed out; the page was closed") });
                }
            }
        };
        if data.len() > 6 * 1024 * 1024 {
            return Err(BrowserError::new(
                "result_too_large",
                "Browser result exceeds 6 MiB",
            ));
        }
        let result: Value = serde_json::from_str(&data).map_err(|error| {
            if effect {
                BrowserError::unknown()
            } else {
                platform_error(error)
            }
        })?;
        unpack(result)
    }
    pub async fn info(&self, deadline: Instant) -> Result<Value, BrowserError> {
        let mut info = self
            .evaluate(&scripts::info(&self.key), deadline, false)
            .await?;
        info["tabId"] = json!(self.id);
        info["active"] =
            json!(self.browser.active.lock().unwrap().as_deref() == Some(self.id.as_str()));
        info["engine"] = json!("webview");
        Ok(info)
    }
    pub async fn ready(
        &self,
        deadline: Instant,
        previous: Option<(Value, u64)>,
        non_blank: bool,
    ) -> Result<Value, BrowserError> {
        loop {
            let info = self.info(deadline).await?;
            let changed = previous.as_ref().is_none_or(|(old, count)| {
                info["documentId"] != old["documentId"]
                    || info["url"] != old["url"]
                    || self.finished.load(Ordering::Acquire) > *count
            });
            if changed
                && (!non_blank || info["url"] != "about:blank")
                && info["documentId"].is_string()
                && matches!(info["ready"].as_str(), Some("interactive" | "complete"))
            {
                return Ok(info);
            }
            if Instant::now() >= deadline {
                self.close().await?;
                return Err(BrowserError::new(
                    "timeout",
                    "Navigation did not settle; browser page was closed",
                ));
            }
            sleep(Duration::from_millis(40)).await;
        }
    }
    pub async fn navigate(
        &self,
        operation: Operation,
        deadline: Instant,
    ) -> Result<Value, BrowserError> {
        let previous = self.info(deadline).await?;
        let count = self.finished.load(Ordering::Acquire);
        match operation {
            Operation::Navigate { url } => self
                .window()?
                .navigate(url.parse().map_err(platform_error)?)
                .map_err(platform_error)?,
            Operation::Reload {} => self.window()?.reload().map_err(platform_error)?,
            Operation::Back {} | Operation::Forward {} => {
                let delta = if matches!(operation, Operation::Back {}) {
                    -1
                } else {
                    1
                };
                let result=self.evaluate(&format!("(() => {{ const possible = history.length>1; if(possible)history.go({delta}); return {{possible}}; }})()"),deadline,true).await?;
                return Ok(
                    json!({"tabId":self.id,"requested":result["possible"],"navigationMayBePending":true,"hint":"Use snapshot or wait to observe the resulting document; history may already be at its boundary"}),
                );
            }
            _ => unreachable!(),
        }
        // Navigation has already been dispatched; cancellation cannot turn its
        // waiter into detached work. Wait for the new document or close it.
        self.ready(deadline, Some((previous, count)), false).await
    }
    async fn port(
        &self,
        method: &str,
        args: Value,
        document: Option<&str>,
        deadline: Instant,
        effect: bool,
    ) -> Result<Value, BrowserError> {
        self.evaluate(
            &scripts::call(&self.key, method, args, document),
            deadline,
            effect,
        )
        .await
    }
    pub async fn dom(
        &self,
        operation: Operation,
        deadline: Instant,
        cancel: CancellationToken,
    ) -> Result<Value, BrowserError> {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let info = self.ready(deadline, None, false).await?;
        let document = info["documentId"].as_str().unwrap();
        if operation.observation() {
            let prepared = self
                .engine
                .lock()
                .unwrap()
                .prepare(document, operation.clone())?;
            let raw: RawDocument = serde_json::from_value(
                self.port(
                    "collect",
                    json!([prepared]),
                    Some(document),
                    deadline,
                    false,
                )
                .await?,
            )
            .map_err(platform_error)?;
            return self.engine.lock().unwrap().observe(raw, operation);
        }
        if let Operation::Evaluate { expression } = &operation {
            let job = uuid::Uuid::now_v7().to_string();
            self.evaluate(
                &scripts::start_evaluation(&self.key, &job, expression),
                deadline,
                true,
            )
            .await?;
            loop {
                if cancel.is_cancelled() {
                    self.close().await?;
                    return Err(BrowserError::unknown());
                }
                let result = self
                    .evaluate(&scripts::evaluation_result(&self.key, &job), deadline, true)
                    .await?;
                if result["pending"] == false {
                    return unpack(result["result"].clone());
                }
                if Instant::now() >= deadline {
                    self.close().await?;
                    return Err(BrowserError::unknown());
                }
                sleep(Duration::from_millis(40)).await;
            }
        }
        let prepared = self
            .engine
            .lock()
            .unwrap()
            .prepare(document, operation.clone())?;
        let actionable = match &operation {
            Operation::Click { .. }
            | Operation::Fill { .. }
            | Operation::Type { .. }
            | Operation::Check { .. }
            | Operation::Select { .. }
            | Operation::Hover { .. }
            | Operation::Focus { .. } => vec!["locator"],
            Operation::Drag { .. } => vec!["source", "destination"],
            _ => vec![],
        };
        for field in actionable {
            let state: Actionability = serde_json::from_value(
                self.port(
                    "state",
                    json!([prepared[field]]),
                    Some(document),
                    deadline,
                    false,
                )
                .await?,
            )
            .map_err(platform_error)?;
            check_actionability(state)?;
        }
        let chord = if let Operation::Press { key, .. } = &operation {
            serde_json::to_value(parse_key(key)?).map_err(platform_error)?
        } else {
            Value::Null
        };
        loop {
            if cancel.is_cancelled() {
                return Err(cancelled());
            }
            // A condition deadline is not a lost renderer callback. Never
            // dispatch another evaluation after the wait budget is exhausted.
            if matches!(operation, Operation::Wait { .. }) && Instant::now() >= deadline {
                return Err(BrowserError::new(
                    "timeout",
                    "Browser wait condition timed out",
                ));
            }
            let result = self
                .port(
                    "perform",
                    json!([prepared, chord]),
                    Some(document),
                    deadline,
                    !operation.read_only(),
                )
                .await?;
            if !matches!(operation, Operation::Wait { .. }) || result["matched"] == true {
                return Ok(result);
            }
            if Instant::now() >= deadline {
                return Err(BrowserError::new(
                    "timeout",
                    "Browser wait condition timed out",
                ));
            }
            tokio::select! { _=cancel.cancelled()=>return Err(cancelled()), _=tokio::time::sleep_until(deadline.min(Instant::now()+Duration::from_millis(40)))=>{} }
        }
    }
}
fn unpack(value: Value) -> Result<Value, BrowserError> {
    if value["ok"] == true {
        Ok(value["value"].clone())
    } else {
        Err(BrowserError::new(
            value["error"]["code"].as_str().unwrap_or("page_error"),
            value["error"]["message"]
                .as_str()
                .unwrap_or("Browser returned an invalid result"),
        ))
    }
}
fn platform_error(error: impl std::fmt::Display) -> BrowserError {
    BrowserError::new("webview_error", error.to_string())
}
fn allowed_url(url: &tauri::Url) -> bool {
    matches!(url.scheme(), "http" | "https") || url.as_str() == "about:blank"
}
