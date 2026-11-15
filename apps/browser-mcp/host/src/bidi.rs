use crate::{config::validate_loopback_url, logs::EventLog, runtime::ConnectionInfo};
use dolores_browser::{
    Browser, BrowserError, Capability, CookieMode, DomEngine, Hello, Invocation, LogMode,
    NetworkDecision, Operation, PROTOCOL_VERSION, check_actionability, parse_key,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

type Reply = oneshot::Sender<Result<Value, BrowserError>>;
const DOM_PORT: &str = dolores_browser::DOM_PORT_SCRIPT;
mod cookies;

pub struct BidiDriver {
    pub info: ConnectionInfo,
    outgoing: mpsc::Sender<Value>,
    pending: Mutex<HashMap<u64, Reply>>,
    next: AtomicU64,
    pub closed: CancellationToken,
    pub events: broadcast::Sender<&'static str>,
    engines: Mutex<HashMap<String, Arc<Mutex<DomEngine>>>>,
    network: Mutex<EventLog>,
    console: Mutex<EventLog>,
    intercepts: Mutex<HashMap<String, Vec<String>>>,
}

impl BidiDriver {
    pub async fn connect(endpoint: &str) -> Result<Arc<Self>, BrowserError> {
        validate_loopback_url(endpoint)
            .map_err(|error| BrowserError::invalid(error.to_string()))?;
        if !endpoint.starts_with("ws://") {
            return Err(BrowserError::invalid(
                "BiDi requires a loopback ws:// endpoint",
            ));
        }
        let (socket, _) = tokio::time::timeout(
            Duration::from_secs(10),
            tokio_tungstenite::connect_async(endpoint),
        )
        .await
        .map_err(|_| BrowserError::new("timeout", "Firefox connection timed out"))?
        .map_err(browser_error)?;
        let (outgoing, mut receiver) = mpsc::channel::<Value>(64);
        let driver = Arc::new(Self {
            info: ConnectionInfo {
                id: Uuid::now_v7().to_string(),
                hello: Hello {
                    protocol: PROTOCOL_VERSION,
                    instance_id: Uuid::now_v7().to_string(),
                    browser: Browser::Firefox,
                    extension_id: "webdriver-bidi".into(),
                    version: "WebDriver BiDi".into(),
                    capabilities: BTreeSet::from([
                        Capability::Dom,
                        Capability::Evaluate,
                        Capability::Tabs,
                        Capability::Frames,
                        Capability::Screenshot,
                        Capability::Cookies,
                        Capability::Storage,
                        Capability::Upload,
                        Capability::Network,
                        Capability::NetworkIntercept,
                        Capability::Console,
                        Capability::Emulation,
                        Capability::Dialog,
                        Capability::TrustedInput,
                        Capability::Bidi,
                    ]),
                },
                driver: "bidi",
            },
            outgoing,
            pending: Mutex::default(),
            next: AtomicU64::new(1),
            closed: CancellationToken::new(),
            events: broadcast::channel(128).0,
            engines: Mutex::default(),
            network: Mutex::default(),
            console: Mutex::default(),
            intercepts: Mutex::default(),
        });
        let weak = Arc::downgrade(&driver);
        let closed = driver.closed.clone();
        tokio::spawn(async move {
            let (mut sink, mut stream) = socket.split();
            loop {
                tokio::select! {
                    _ = closed.cancelled() => break,
                    message = receiver.recv() => match message { Some(value) => if sink.send(Message::Text(value.to_string().into())).await.is_err() { break; }, None => break },
                    incoming = stream.next() => match incoming {
                        Some(Ok(Message::Text(text))) => {
                            let Some(driver) = weak.upgrade() else { break; };
                            if let Ok(value) = serde_json::from_str::<Value>(&text) { driver.incoming(value); }
                        },
                        Some(Ok(Message::Ping(data))) => { if sink.send(Message::Pong(data)).await.is_err() { break; } },
                        Some(Ok(Message::Pong(_))) => {},
                        _ => break,
                    }
                }
            }
            if let Some(driver) = weak.upgrade() {
                driver.close();
            }
            let _ = sink.close().await;
        });
        driver
            .command(
                "session.new",
                json!({"capabilities":{"alwaysMatch":{"browserName":"firefox"}}}),
                10_000,
                CancellationToken::new(),
                false,
            )
            .await?;
        driver
            .command(
                "session.subscribe",
                json!({"events":[
                    "browsingContext.contextCreated", "browsingContext.contextDestroyed",
                    "browsingContext.navigationStarted", "browsingContext.domContentLoaded"
                ]}),
                10_000,
                CancellationToken::new(),
                false,
            )
            .await?;
        Ok(driver)
    }
    fn incoming(&self, value: Value) {
        if let Some(id) = value["id"].as_u64() {
            if let Some(reply) = self.pending.lock().unwrap().remove(&id) {
                let response = if value["type"] == "error" {
                    Err(BrowserError::new(
                        if value["error"] == "unknown command"
                            || value["error"] == "unsupported operation"
                        {
                            "unsupported"
                        } else {
                            "browser_error"
                        },
                        format!("{}: {}", value["error"], value["message"]),
                    ))
                } else {
                    Ok(value["result"].clone())
                };
                let _ = reply.send(response);
            }
        } else if let Some(method) = value["method"].as_str() {
            let buffer = if method.starts_with("network.") {
                Some(&self.network)
            } else if method.starts_with("log.") {
                Some(&self.console)
            } else {
                None
            };
            if let Some(buffer) = buffer {
                buffer.lock().unwrap().push(value.clone());
            }
            let entity = if method.starts_with("network.") {
                "network"
            } else if method.starts_with("log.") {
                "console"
            } else if matches!(
                method,
                "browsingContext.contextCreated" | "browsingContext.contextDestroyed"
            ) {
                "tabs"
            } else {
                "document"
            };
            if method == "browsingContext.contextDestroyed" {
                if let Some(context) = value["params"]["context"].as_str() {
                    self.engines.lock().unwrap().remove(context);
                    self.intercepts.lock().unwrap().remove(context);
                }
            }
            let _ = self.events.send(entity);
        }
    }
    pub fn close(&self) {
        self.closed.cancel();
        for (_, reply) in self.pending.lock().unwrap().drain() {
            let _ = reply.send(Err(BrowserError::unknown()));
        }
    }
    async fn command(
        &self,
        method: &str,
        params: Value,
        timeout: u64,
        cancellation: CancellationToken,
        mutating: bool,
    ) -> Result<Value, BrowserError> {
        if self.closed.is_cancelled() {
            return Err(BrowserError::new(
                "disconnected",
                "Firefox BiDi connection is closed",
            ));
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, sender);
        let _cleanup = BidiPending { driver: self, id };
        let message = json!({"id":id,"method":method,"params":params});
        tokio::select! {
            _ = cancellation.cancelled() => return Err(BrowserError::new("cancelled", "Cancelled before dispatch")),
            sent = self.outgoing.send(message) => sent.map_err(|_| BrowserError::new("disconnected", "Firefox command queue closed"))?,
        }
        tokio::select! {
            _ = cancellation.cancelled() => Err(if mutating { BrowserError::unknown() } else { BrowserError::new("cancelled", "BiDi read cancelled") }),
            result = tokio::time::timeout(Duration::from_millis(timeout), receiver) => match result {
                Ok(Ok(result)) => result,
                _ => Err(if mutating { BrowserError::unknown() } else { BrowserError::new("timeout", "BiDi read timed out") }),
            }
        }
    }
    async fn dom(
        &self,
        context: &str,
        method: &str,
        arguments: Value,
        timeout: u64,
        cancellation: CancellationToken,
    ) -> Result<Value, BrowserError> {
        let source = DOM_PORT.replacen("export function", "function", 1);
        let function = format!(
            "async function(encoded) {{ {source}; const port = globalThis.__doloresDomPort ??= createDomPort(); return JSON.stringify(await port[{}](...JSON.parse(encoded))); }}",
            serde_json::to_string(method).unwrap()
        );
        let response = self.command("script.callFunction", json!({"functionDeclaration":function,"target":{"context":context,"sandbox":"dolores-browser"},"arguments":[{"type":"string","value":arguments.to_string()}],"awaitPromise":true}), timeout, cancellation, !matches!(method, "collect" | "identity")).await?;
        remote_json(response)
    }
    pub async fn execute(
        &self,
        invocation: Invocation,
        cancellation: CancellationToken,
    ) -> Result<Value, BrowserError> {
        let Invocation {
            target,
            operation,
            timeout_ms,
            ..
        } = invocation;
        let context = target
            .as_ref()
            .map(|target| target.frame_id.as_deref().unwrap_or(&target.tab_id))
            .unwrap_or("");
        let call = |method, params, mutating| {
            self.command(method, params, timeout_ms, cancellation.clone(), mutating)
        };
        match operation.clone() {
            Operation::Tabs {} => {
                let result = call("browsingContext.getTree", json!({"maxDepth":0}), false).await?;
                Ok(json!({"tabs":result["contexts"].as_array().map(|contexts| contexts.iter().map(|context| json!({"tabId":context["context"],"url":context["url"],"title":""})).collect::<Vec<_>>()).unwrap_or_default()}))
            },
            Operation::NewTab { url, active } => {
                // Create, navigate and activate are separate effects. Firefox can
                // leave an active create pending while the initial blank document
                // waits for focus; background creation has an independent settlement.
                let result=call("browsingContext.create",json!({"type":"tab","background":true}),true).await?;
                let tab=result["context"].as_str().ok_or_else(||BrowserError::new("browser_error","Firefox did not return a tab context"))?;
                if url!="about:blank" {call("browsingContext.navigate",json!({"context":tab,"url":url,"wait":"interactive"}),true).await?;}
                if active {call("browsingContext.activate",json!({"context":tab}),true).await?;}
                Ok(json!({"tabId":tab}))
            },
            Operation::CloseTab {} => call("browsingContext.close", json!({"context":context}), true).await,
            Operation::ActivateTab {} => call("browsingContext.activate", json!({"context":context}), true).await,
            Operation::Navigate { url } => call("browsingContext.navigate", json!({"context":context,"url":url,"wait":"interactive"}), true).await,
            Operation::Reload {} => call("browsingContext.reload", json!({"context":context,"wait":"interactive"}), true).await,
            Operation::Back {} | Operation::Forward {} => call("browsingContext.traverseHistory", json!({"context":context,"delta":if matches!(operation, Operation::Back {}) { -1 } else { 1 }}), true).await,
            Operation::Frames {} => {
                let result = call("browsingContext.getTree", json!({"root":context}), false).await?;
                let mut frames = Vec::new();
                fn walk(context: &Value, parent: Option<&str>, frames: &mut Vec<Value>) {
                    frames.push(json!({"frameId":context["context"],"parentFrameId":parent,"url":context["url"]}));
                    if let Some(children) = context["children"].as_array() { for child in children { walk(child, context["context"].as_str(), frames); } }
                }
                if let Some(contexts) = result["contexts"].as_array() { for context in contexts { walk(context, None, &mut frames); } }
                Ok(json!({"frames":frames}))
            },
            Operation::Evaluate { expression } => {
                let value = call("script.evaluate", json!({"expression":expression,"target":{"context":context},"awaitPromise":true,"serializationOptions":{"maxObjectDepth":20}}), true).await?;
                if value["type"] == "exception" { return Err(BrowserError::new("javascript_error", value["exceptionDetails"].to_string())); }
                Ok(json!({"value":deserialize_remote(&value["result"])}))
            },
            Operation::Screenshot { full_page } => { let result = call("browsingContext.captureScreenshot", json!({"context":context,"origin":if full_page { "document" } else { "viewport" },"format":{"type":"image/png"}}), false).await?; Ok(json!({"data":result["data"],"mimeType":"image/png"})) },
            Operation::Network { mode, limit } | Operation::Console { mode, limit } => {
                let network = matches!(operation, Operation::Network { .. });
                let events = if network { vec!["network.beforeRequestSent","network.responseCompleted","network.fetchError"] } else { vec!["log.entryAdded"] };
                if mode == LogMode::Start { call("session.subscribe", json!({"events":events,"contexts":[context]}), true).await?; }
                if mode == LogMode::Stop { call("session.unsubscribe", json!({"events":events,"contexts":[context]}), true).await?; }
                let mut buffer = if network { self.network.lock().unwrap() } else { self.console.lock().unwrap() };
                if mode == LogMode::Clear { buffer.clear(context); }
                Ok(buffer.read(context, limit))
            },
            Operation::Intercept { patterns } => {
                let ids = self.intercepts.lock().unwrap().remove(context).unwrap_or_default();
                for id in ids { call("network.removeIntercept", json!({"intercept":id}), true).await?; }
                if patterns.is_empty() { return Ok(json!({"enabled":false})); }
                call("session.subscribe", json!({"events":["network.beforeRequestSent"],"contexts":[context]}), true).await?;
                let response = call("network.addIntercept", json!({"phases":["beforeRequestSent"],"contexts":[context],"urlPatterns":patterns.into_iter().map(|pattern| json!({"type":"string","pattern":pattern})).collect::<Vec<_>>()}), true).await?;
                if let Some(id) = response["intercept"].as_str() { self.intercepts.lock().unwrap().entry(context.into()).or_default().push(id.into()); }
                Ok(response)
            },
            Operation::Respond { request_id, decision, response } => {
                let method = match decision { NetworkDecision::Continue => "network.continueRequest", NetworkDecision::Abort => "network.failRequest", NetworkDecision::Fulfill => "network.provideResponse" };
                let mut params = response.unwrap_or_else(|| json!({}));
                params["request"] = json!(request_id);
                call(method, params, true).await
            },
            Operation::Dialog { accept, text } => call("browsingContext.handleUserPrompt", json!({"context":context,"accept":accept,"userText":text.unwrap_or_default()}), true).await,
            Operation::Cookies { mode, url, cookie } => {
                let partition = if context.is_empty() { json!({}) } else { json!({"partition":{"type":"context","context":context}}) };
                let mut params = partition;
                let method = match mode {
                    CookieMode::Get => "storage.getCookies",
                    CookieMode::Set => { params["cookie"] = cookies::descriptor(cookie.ok_or_else(|| BrowserError::invalid("cookie is required"))?, url.as_deref(), true)?; "storage.setCookie" },
                    CookieMode::Remove => { params["filter"] = cookies::descriptor(cookie.ok_or_else(|| BrowserError::invalid("cookie filter is required"))?, url.as_deref(), false)?; "storage.deleteCookies" },
                };
                let result = call(method, params, mode != CookieMode::Get).await?;
                if mode == CookieMode::Get { cookies::normalize(result, url.as_deref()) } else { Ok(result) }
            },
            Operation::Emulate { width, height, user_agent, offline, timezone, geolocation } => {
                if width.is_some() || height.is_some() { call("browsingContext.setViewport", json!({"context":context,"viewport":{"width":width.unwrap_or(1280),"height":height.unwrap_or(720)}}), true).await?; }
                if let Some(user_agent) = user_agent { call("emulation.setUserAgentOverride", json!({"contexts":[context],"userAgent":user_agent}), true).await?; }
                if let Some(offline) = offline { call("network.setNetworkConditions", json!({"contexts":[context],"networkConditions":if offline { json!({"type":"offline"}) } else { Value::Null }}), true).await?; }
                if let Some(timezone) = timezone { call("emulation.setTimezoneOverride", json!({"contexts":[context],"timezone":timezone}), true).await?; }
                if let Some(geolocation) = geolocation { call("emulation.setGeolocationOverride", json!({"contexts":[context],"coordinates":geolocation}), true).await?; }
                Ok(json!({"updated":true}))
            },
            Operation::Bidi { method, params } => call(&method, params, true).await,
            Operation::Cdp { .. } | Operation::Pdf { .. } | Operation::Windows { .. } | Operation::Downloads { .. } => Err(BrowserError::unsupported("This Firefox BiDi connection does not provide that operation")),
            _ => self.dom_operation(context, operation, timeout_ms, cancellation).await,
        }
    }
    fn engine(&self, context: &str) -> Arc<Mutex<DomEngine>> {
        self.engines
            .lock()
            .unwrap()
            .entry(context.into())
            .or_default()
            .clone()
    }
    async fn dom_operation(
        &self,
        context: &str,
        operation: Operation,
        timeout: u64,
        cancellation: CancellationToken,
    ) -> Result<Value, BrowserError> {
        let document = self
            .dom(
                context,
                "identity",
                json!([]),
                timeout,
                cancellation.clone(),
            )
            .await?;
        let document = document
            .as_str()
            .ok_or_else(|| BrowserError::new("browser_error", "Missing document identity"))?;
        let mut prepared = self
            .engine(context)
            .lock()
            .unwrap()
            .prepare(document, operation.clone())?;
        if operation.observation() {
            prepared["documentId"] = json!(document);
            let raw = self
                .dom(context, "collect", json!([prepared]), timeout, cancellation)
                .await?;
            let raw = serde_json::from_value(raw).map_err(browser_error)?;
            return self.engine(context).lock().unwrap().observe(raw, operation);
        }
        let locator = prepared["locator"].clone();
        let needs_point = matches!(
            operation,
            Operation::Click { .. }
                | Operation::Hover { .. }
                | Operation::Type { .. }
                | Operation::Fill { .. }
                | Operation::Focus { .. }
                | Operation::Check { .. }
                | Operation::Select { .. }
        );
        let point = if needs_point {
            Some(check_actionability(
                serde_json::from_value(
                    self.dom(
                        context,
                        "state",
                        json!([locator]),
                        timeout,
                        cancellation.clone(),
                    )
                    .await?,
                )
                .map_err(browser_error)?,
            )?)
        } else {
            None
        };
        match operation {
            operation @ (Operation::Click { .. } | Operation::Hover { .. }) => {
                let point = point.unwrap();
                let mut actions = vec![
                    json!({"type":"pointerMove","x":point["x"].as_f64().unwrap().round(),"y":point["y"].as_f64().unwrap().round(),"duration":0}),
                ];
                if let Operation::Click { button, count, .. } = operation {
                    let button = match button {
                        dolores_browser::MouseButton::Left => 0,
                        dolores_browser::MouseButton::Middle => 1,
                        dolores_browser::MouseButton::Right => 2,
                    };
                    for _ in 0..count {
                        actions.extend([
                            json!({"type":"pointerDown","button":button}),
                            json!({"type":"pointerUp","button":button}),
                        ]);
                    }
                }
                self.command("input.performActions", json!({"context":context,"actions":[{"type":"pointer","id":"dolores-mouse","parameters":{"pointerType":"mouse"},"actions":actions}]}), timeout, cancellation, true).await?;
                Ok(json!({"inputMode":"trusted"}))
            }
            Operation::Press { key, .. } => {
                if !locator.is_null() {
                    self.dom(
                        context,
                        "perform",
                        json!([{"action":"focus","locator":locator}]),
                        timeout,
                        cancellation.clone(),
                    )
                    .await?;
                }
                let chord = parse_key(&key)?;
                let key = webdriver_key(&chord.key);
                let mut actions = Vec::new();
                let modifiers = [
                    (1, "\u{e00a}"),
                    (2, "\u{e009}"),
                    (4, "\u{e03d}"),
                    (8, "\u{e008}"),
                ];
                for (mask, key) in modifiers {
                    if chord.modifiers & mask != 0 {
                        actions.push(json!({"type":"keyDown","value":key}));
                    }
                }
                actions.extend([
                    json!({"type":"keyDown","value":key}),
                    json!({"type":"keyUp","value":key}),
                ]);
                for (mask, key) in modifiers.into_iter().rev() {
                    if chord.modifiers & mask != 0 {
                        actions.push(json!({"type":"keyUp","value":key}));
                    }
                }
                self.command("input.performActions", json!({"context":context,"actions":[{"type":"key","id":"dolores-keyboard","actions":actions}]}), timeout, cancellation, true).await?;
                Ok(json!({"inputMode":"trusted"}))
            }
            Operation::Upload { files, .. } => {
                let source = DOM_PORT.replacen("export function", "function", 1);
                let function = format!(
                    "function(locatorJson) {{ {source}; return (globalThis.__doloresDomPort ??= createDomPort()).element(JSON.parse(locatorJson)); }}"
                );
                let element = self.command("script.callFunction", json!({"functionDeclaration":function,"target":{"context":context,"sandbox":"dolores-browser"},"arguments":[{"type":"string","value":locator.to_string()}],"awaitPromise":false}), timeout, cancellation.clone(), false).await?;
                let shared = element["result"]["sharedId"].as_str().ok_or_else(|| {
                    BrowserError::new("not_found", "Firefox did not return a file input node")
                })?;
                self.command(
                    "input.setFiles",
                    json!({"context":context,"element":{"sharedId":shared},"files":files}),
                    timeout,
                    cancellation,
                    true,
                )
                .await
            }
            Operation::Wait { .. } => {
                let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout);
                loop {
                    let value = self
                        .dom(
                            context,
                            "perform",
                            json!([prepared]),
                            timeout,
                            cancellation.clone(),
                        )
                        .await?;
                    if value["matched"] == true {
                        break Ok(value);
                    }
                    if tokio::time::Instant::now() >= deadline {
                        break Err(BrowserError::new("timeout", "Wait condition timed out"));
                    }
                    tokio::select! { _ = cancellation.cancelled() => break Err(BrowserError::new("cancelled", "Wait cancelled")), _ = tokio::time::sleep(Duration::from_millis(50)) => {} }
                }
            }
            _ => {
                self.dom(context, "perform", json!([prepared]), timeout, cancellation)
                    .await
            }
        }
    }
}

struct BidiPending<'a> {
    driver: &'a BidiDriver,
    id: u64,
}
impl Drop for BidiPending<'_> {
    fn drop(&mut self) {
        self.driver.pending.lock().unwrap().remove(&self.id);
    }
}
fn browser_error(error: impl ToString) -> BrowserError {
    BrowserError::new("browser_error", error.to_string())
}
fn remote_json(value: Value) -> Result<Value, BrowserError> {
    if value["type"] == "exception" {
        return Err(BrowserError::new(
            "javascript_error",
            value["exceptionDetails"].to_string(),
        ));
    }
    serde_json::from_str(value["result"]["value"].as_str().ok_or_else(|| {
        BrowserError::new(
            "browser_error",
            "BiDi DOM port returned a non-string result",
        )
    })?)
    .map_err(browser_error)
}
fn deserialize_remote(value: &Value) -> Value {
    match value["type"].as_str().unwrap_or("") {
        "undefined" | "null" => Value::Null,
        "array" => Value::Array(
            value["value"]
                .as_array()
                .map(|array| array.iter().map(deserialize_remote).collect())
                .unwrap_or_default(),
        ),
        "object" => {
            let mut object = serde_json::Map::new();
            if let Some(entries) = value["value"].as_array() {
                for entry in entries {
                    if let Some(key) = entry[0].as_str() {
                        object.insert(key.into(), deserialize_remote(&entry[1]));
                    }
                }
            }
            Value::Object(object)
        }
        _ => value["value"].clone(),
    }
}
fn webdriver_key(key: &str) -> &str {
    match key {
        "Enter" => "\u{e007}",
        "Tab" => "\u{e004}",
        "Escape" => "\u{e00c}",
        "Backspace" => "\u{e003}",
        "Delete" => "\u{e017}",
        "ArrowLeft" => "\u{e012}",
        "ArrowUp" => "\u{e013}",
        "ArrowRight" => "\u{e014}",
        "ArrowDown" => "\u{e015}",
        "Home" => "\u{e011}",
        "End" => "\u{e010}",
        "PageUp" => "\u{e00e}",
        "PageDown" => "\u{e00f}",
        _ => key,
    }
}
