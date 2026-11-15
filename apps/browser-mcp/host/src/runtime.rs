use dolores_browser::{BrowserError, Hello, HostMessage, Invocation, Operation};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{RwLock, broadcast, mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::bidi::BidiDriver;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionInfo {
    pub id: String,
    #[serde(flatten)]
    pub hello: Hello,
    pub driver: &'static str,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Invalidation {
    pub revision: u64,
    pub entity: String,
    pub connection_id: String,
    pub tab_id: Option<String>,
}

struct Pending {
    sender: oneshot::Sender<Result<Value, BrowserError>>,
    mutating: bool,
}

pub struct ExtensionDriver {
    pub info: ConnectionInfo,
    pub outgoing: mpsc::Sender<HostMessage>,
    pending: Mutex<HashMap<String, Pending>>,
    pub closed: CancellationToken,
}

impl ExtensionDriver {
    pub fn new(hello: Hello, outgoing: mpsc::Sender<HostMessage>) -> Arc<Self> {
        Arc::new(Self {
            info: ConnectionInfo {
                id: Uuid::now_v7().to_string(),
                hello,
                driver: "extension",
            },
            outgoing,
            pending: Mutex::new(HashMap::new()),
            closed: CancellationToken::new(),
        })
    }
    pub fn complete(&self, id: &str, value: Value, error: Option<BrowserError>) {
        if let Some(pending) = self.pending.lock().unwrap().remove(id) {
            let _ = pending.sender.send(error.map_or(Ok(value), Err));
        }
    }
    pub fn disconnect(&self) {
        self.closed.cancel();
        for (_, pending) in self.pending.lock().unwrap().drain() {
            let error = if pending.mutating {
                BrowserError::unknown()
            } else {
                BrowserError::new("disconnected", "Browser extension disconnected")
            };
            let _ = pending.sender.send(Err(error));
        }
    }
    async fn execute(
        self: &Arc<Self>,
        invocation: Invocation,
        cancellation: CancellationToken,
    ) -> Result<Value, BrowserError> {
        let mutating = !invocation.operation.read_only();
        let id = invocation.id.clone();
        let timeout = Duration::from_millis(invocation.timeout_ms);
        let (sender, receiver) = oneshot::channel();
        if self.closed.is_cancelled() {
            return Err(BrowserError::new(
                "disconnected",
                "Browser extension disconnected before dispatch",
            ));
        }
        self.pending
            .lock()
            .unwrap()
            .insert(id.clone(), Pending { sender, mutating });
        let _cleanup = PendingCleanup {
            driver: self.clone(),
            id,
        };
        tokio::select! {
            _ = cancellation.cancelled() => return Err(BrowserError::new("cancelled", "Cancelled before dispatch")),
            result = tokio::time::timeout(timeout, self.outgoing.send(HostMessage::Execute { invocation })) => {
                if !matches!(result, Ok(Ok(()))) { return Err(BrowserError::new("disconnected", "Browser command queue unavailable before dispatch")); }
            }
        }
        tokio::select! {
            _ = cancellation.cancelled() => Err(if mutating { BrowserError::unknown() } else { BrowserError::new("cancelled", "Browser read cancelled") }),
            result = tokio::time::timeout(timeout, receiver) => match result {
                Ok(Ok(result)) => result,
                _ => Err(if mutating { BrowserError::unknown() } else { BrowserError::new("timeout", "Browser read did not complete before its deadline") }),
            }
        }
    }
}

struct PendingCleanup {
    driver: Arc<ExtensionDriver>,
    id: String,
}
impl Drop for PendingCleanup {
    fn drop(&mut self) {
        if self
            .driver
            .pending
            .lock()
            .unwrap()
            .remove(&self.id)
            .is_some()
        {
            let _ = self.driver.outgoing.try_send(HostMessage::Cancel {
                id: self.id.clone(),
            });
        }
    }
}

#[derive(Clone)]
enum Driver {
    Extension(Arc<ExtensionDriver>),
    Bidi(Arc<BidiDriver>),
}
impl Driver {
    fn info(&self) -> &ConnectionInfo {
        match self {
            Self::Extension(driver) => &driver.info,
            Self::Bidi(driver) => &driver.info,
        }
    }
    fn close(&self) {
        match self {
            Self::Extension(driver) => driver.disconnect(),
            Self::Bidi(driver) => driver.close(),
        }
    }
}

pub struct BrowserRuntime {
    drivers: RwLock<BTreeMap<String, Driver>>,
    locks: Mutex<HashMap<String, std::sync::Weak<tokio::sync::Mutex<()>>>>,
    pub events: broadcast::Sender<Invalidation>,
    revision: AtomicU64,
}

impl Default for BrowserRuntime {
    fn default() -> Self {
        Self {
            drivers: RwLock::default(),
            locks: Mutex::default(),
            events: broadcast::channel(256).0,
            revision: AtomicU64::new(0),
        }
    }
}

impl BrowserRuntime {
    pub async fn connections(&self) -> Vec<ConnectionInfo> {
        self.drivers
            .read()
            .await
            .values()
            .map(|driver| driver.info().clone())
            .collect()
    }
    pub fn changed(&self, connection: &str, entity: &str, tab: Option<String>) {
        let revision = self.revision.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.events.send(Invalidation {
            revision,
            entity: entity.into(),
            connection_id: connection.into(),
            tab_id: tab,
        });
    }
    pub async fn attach_extension(&self, driver: Arc<ExtensionDriver>) {
        let info = &driver.info;
        let mut drivers = self.drivers.write().await;
        let duplicates = drivers
            .iter()
            .filter(|(_, old)| {
                old.info().driver == "extension"
                    && old.info().hello.instance_id == info.hello.instance_id
                    && old.info().hello.browser == info.hello.browser
            })
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in duplicates {
            if let Some(old) = drivers.remove(&id) {
                old.close();
            }
        }
        drivers.insert(info.id.clone(), Driver::Extension(driver.clone()));
        drop(drivers);
        self.changed(&info.id, "connections", None);
    }
    pub async fn attach_bidi(self: &Arc<Self>, url: &str) -> Result<ConnectionInfo, BrowserError> {
        let driver = BidiDriver::connect(url).await?;
        let info = driver.info.clone();
        let mut events = driver.events.subscribe();
        let closed = driver.closed.clone();
        self.drivers
            .write()
            .await
            .insert(info.id.clone(), Driver::Bidi(driver));
        self.changed(&info.id, "connections", None);
        let runtime = Arc::downgrade(self);
        let id = info.id.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = closed.cancelled() => {
                        if let Some(runtime) = runtime.upgrade() { runtime.disconnect(&id).await; }
                        break;
                    },
                    event = events.recv() => {
                        let Some(runtime) = runtime.upgrade() else { break; };
                        match event {
                            Ok(entity) => runtime.changed(&id, entity, None),
                            Err(broadcast::error::RecvError::Lagged(_)) => runtime.changed(&id, "all", None),
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                }
            }
        });
        Ok(info)
    }
    pub async fn disconnect(&self, id: &str) {
        if let Some(driver) = self.drivers.write().await.remove(id) {
            driver.close();
            self.changed(id, "connections", None);
        }
    }
    pub async fn shutdown(&self) {
        for (_, driver) in std::mem::take(&mut *self.drivers.write().await) {
            driver.close();
        }
    }
    pub async fn execute(
        &self,
        connection: &str,
        target: Option<dolores_browser::Target>,
        operation: Operation,
        timeout_ms: u64,
        cancellation: CancellationToken,
    ) -> Result<Value, BrowserError> {
        operation.validate()?;
        if operation.needs_target()
            && target
                .as_ref()
                .is_none_or(|target| target.tab_id.is_empty())
        {
            return Err(BrowserError::invalid(
                "This operation requires an explicit tabId",
            ));
        }
        if !(100..=120_000).contains(&timeout_ms) {
            return Err(BrowserError::invalid("timeoutMs must be 100..120000"));
        }
        let timeout_ms = operation.timeout_override_ms().unwrap_or(timeout_ms);
        let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
        let driver = self
            .drivers
            .read()
            .await
            .get(connection)
            .cloned()
            .ok_or_else(|| {
                BrowserError::new(
                    "disconnected",
                    "Unknown connection; query browser_connections again",
                )
            })?;
        if !driver
            .info()
            .hello
            .capabilities
            .contains(&operation.capability())
        {
            return Err(BrowserError::unsupported(format!(
                "This connection does not support {:?}",
                operation.capability()
            )));
        }
        // Serialize writes per explicit target, while allowing dialog/interception replies
        // to unblock an in-flight page command. Clones share these exact locks and drivers.
        let bypass = operation.read_only()
            || matches!(
                operation,
                Operation::Dialog { .. } | Operation::Respond { .. }
            );
        let gate = if bypass {
            None
        } else {
            let key = format!(
                "{connection}:{}",
                target.as_ref().map_or("browser", |target| &target.tab_id)
            );
            let mut locks = self.locks.lock().unwrap();
            locks.retain(|_, lock| lock.strong_count() > 0);
            let gate = locks
                .get(&key)
                .and_then(std::sync::Weak::upgrade)
                .unwrap_or_else(|| Arc::new(tokio::sync::Mutex::new(())));
            locks.insert(key, Arc::downgrade(&gate));
            Some(gate)
        };
        let _guard = if let Some(gate) = gate.as_ref() {
            Some(tokio::select! {
                _ = cancellation.cancelled() => return Err(BrowserError::new("cancelled", "Cancelled while queued")),
                guard = tokio::time::timeout_at(deadline, gate.lock()) => guard.map_err(|_| BrowserError::new("timeout", "Timed out while queued; no browser command was dispatched"))?,
            })
        } else {
            None
        };
        let mut files = Vec::new();
        if let Operation::Upload { files: paths, .. } = &operation {
            use base64::Engine;
            let mut total = 0;
            for path in paths {
                let path = std::path::Path::new(path);
                if !path.is_absolute() {
                    return Err(BrowserError::invalid(
                        "Upload paths must be absolute paths on the browser host",
                    ));
                }
                let metadata = tokio::fs::metadata(path)
                    .await
                    .map_err(|error| BrowserError::new("file_error", error.to_string()))?;
                if !metadata.is_file() {
                    return Err(BrowserError::invalid(
                        "Upload paths must name regular files",
                    ));
                }
                if matches!(driver, Driver::Extension(_)) {
                    total += metadata.len();
                    if total > 16 * 1024 * 1024 {
                        return Err(BrowserError::invalid(
                            "Extension uploads are limited to 16 MiB of regular files per call",
                        ));
                    }
                    let bytes = tokio::fs::read(path)
                        .await
                        .map_err(|error| BrowserError::new("file_error", error.to_string()))?;
                    if bytes.len() as u64 != metadata.len() {
                        return Err(BrowserError::new(
                            "file_changed",
                            "Upload file changed while reading",
                        ));
                    }
                    files.push(dolores_browser::UploadFile {
                        name: path.file_name().unwrap().to_string_lossy().into_owned(),
                        data: base64::engine::general_purpose::STANDARD.encode(bytes),
                    });
                }
            }
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(BrowserError::new(
                "timeout",
                "Timed out before browser dispatch",
            ));
        }
        let read_only = operation.read_only();
        let invocation = Invocation {
            id: Uuid::now_v7().to_string(),
            target,
            operation,
            timeout_ms,
            files,
        };
        let control = cancellation.child_token();
        let execution = async {
            match driver {
                Driver::Extension(driver) => driver.execute(invocation, control.clone()).await,
                Driver::Bidi(driver) => driver.execute(invocation, control.clone()).await,
            }
        };
        match tokio::time::timeout_at(deadline, execution).await {
            Ok(result) => result,
            Err(_) => {
                control.cancel();
                Err(if read_only {
                    BrowserError::new("timeout", "Browser read deadline exceeded")
                } else {
                    BrowserError::unknown()
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dolores_browser::{Browser, Capability, PROTOCOL_VERSION};
    fn hello() -> Hello {
        Hello {
            protocol: PROTOCOL_VERSION,
            instance_id: "test-profile".into(),
            browser: Browser::Chrome,
            extension_id: "test".into(),
            version: "1".into(),
            capabilities: [Capability::Tabs, Capability::Dom].into(),
        }
    }
    #[tokio::test]
    async fn runtime_clones_share_instances_and_serialize_only_the_same_tab() {
        let runtime = Arc::new(BrowserRuntime::default());
        let (outgoing, mut receiver) = mpsc::channel(4);
        let driver = ExtensionDriver::new(hello(), outgoing);
        runtime.attach_extension(driver.clone()).await;
        let spawn_fill = |tab: &str, text: &str| {
            let runtime = runtime.clone();
            let connection = driver.info.id.clone();
            let target = Some(dolores_browser::Target {
                tab_id: tab.into(),
                frame_id: None,
            });
            let operation = Operation::Fill {
                locator: "#input".into(),
                text: text.into(),
            };
            tokio::spawn(async move {
                runtime
                    .execute(
                        &connection,
                        target,
                        operation,
                        2000,
                        CancellationToken::new(),
                    )
                    .await
            })
        };
        let first = spawn_fill("1", "parent");
        let Some(HostMessage::Execute {
            invocation: first_call,
        }) = receiver.recv().await
        else {
            panic!("missing first command")
        };
        let second = spawn_fill("1", "child");
        assert!(
            tokio::time::timeout(Duration::from_millis(50), receiver.recv())
                .await
                .is_err()
        );
        let other = spawn_fill("2", "independent");
        let Some(HostMessage::Execute {
            invocation: other_call,
        }) = receiver.recv().await
        else {
            panic!("missing independent command")
        };
        assert_eq!(other_call.target.unwrap().tab_id, "2");
        driver.complete(&other_call.id, serde_json::json!({"ok":true}), None);
        driver.complete(&first_call.id, serde_json::json!({"ok":true}), None);
        let Some(HostMessage::Execute {
            invocation: second_call,
        }) = receiver.recv().await
        else {
            panic!("missing queued command")
        };
        assert_eq!(second_call.target.unwrap().tab_id, "1");
        driver.complete(&second_call.id, serde_json::json!({"ok":true}), None);
        first.await.unwrap().unwrap();
        second.await.unwrap().unwrap();
        other.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn disconnect_after_mutation_is_unknown_and_never_replayed() {
        let runtime = Arc::new(BrowserRuntime::default());
        let (outgoing, mut receiver) = mpsc::channel(4);
        let driver = ExtensionDriver::new(hello(), outgoing);
        runtime.attach_extension(driver.clone()).await;
        let task = {
            let runtime = runtime.clone();
            let id = driver.info.id.clone();
            tokio::spawn(async move {
                runtime
                    .execute(
                        &id,
                        None,
                        Operation::NewTab {
                            url: "about:blank".into(),
                            active: false,
                        },
                        1000,
                        CancellationToken::new(),
                    )
                    .await
            })
        };
        assert!(matches!(
            receiver.recv().await,
            Some(HostMessage::Execute { .. })
        ));
        driver.disconnect();
        assert_eq!(task.await.unwrap().unwrap_err().code, "outcome_unknown");
        assert!(receiver.try_recv().is_err());
        assert!(driver.pending.lock().unwrap().is_empty());
    }
    #[tokio::test]
    async fn rejects_missing_target_and_missing_capability_before_dispatch() {
        let runtime = BrowserRuntime::default();
        let (outgoing, mut receiver) = mpsc::channel(4);
        let driver = ExtensionDriver::new(hello(), outgoing);
        runtime.attach_extension(driver.clone()).await;
        let token = CancellationToken::new();
        assert_eq!(
            runtime
                .execute(
                    &driver.info.id,
                    None,
                    Operation::Click {
                        locator: "button".into(),
                        button: Default::default(),
                        count: 1
                    },
                    1000,
                    token.clone()
                )
                .await
                .unwrap_err()
                .code,
            "invalid_params"
        );
        assert_eq!(
            runtime
                .execute(
                    &driver.info.id,
                    Some(dolores_browser::Target {
                        tab_id: "1".into(),
                        frame_id: None
                    }),
                    Operation::Pdf { landscape: false },
                    1000,
                    token
                )
                .await
                .unwrap_err()
                .code,
            "unsupported"
        );
        assert!(receiver.try_recv().is_err());
    }
}
