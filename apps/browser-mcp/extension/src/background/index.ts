import init, { Engine } from "../wasm/dolores_browser_wasm.js";
import { api } from "../shared/browser.js";
import { PROTOCOL, NATIVE_HOST, errorData, failure, unpack, type Invocation } from "../shared/protocol.js";
import { browserKind } from "../config.js";
import { WebExtensionDriver } from "../adapters/webextension.js";
import { PageEngines } from "./page-engine.js";

const ready = init({ module_or_path: new URL("../wasm/dolores_browser_wasm_bg.wasm", import.meta.url) });
const pageEngines = new PageEngines(() => new Engine());
let engine: Engine, native: any, connecting = false, retry: ReturnType<typeof setTimeout> | undefined;
let revision = 0, connectionId: string | undefined, status = "disconnected", lastError = "";
let mcpConfig: object | undefined;
let releasing: Promise<void> = Promise.resolve();
const running = new Map<string, AbortController>(), queues = new Map<string, Promise<void>>();
const completed = new Map<string, any>(), chunks = new Map<string, { pieces: string[]; total: number; created: number }>();
const driver = new WebExtensionDriver(browserKind, changed, key => unpack(engine.key(key)));
const invalidated = new Map<string, ReturnType<typeof setTimeout>>();

function send(value: any) { try { native?.postMessage(value); } catch { disconnect(); } }
function changed(entity: string, tabId?: string) {
  const key = `${entity}:${tabId ?? ""}`;
  if (invalidated.has(key)) return;
  invalidated.set(key, setTimeout(() => { invalidated.delete(key); send({ type: "changed", revision: ++revision, entity, ...(tabId ? { tabId } : {}) }); }, 100));
}
function disconnect() {
  connectionId = undefined; status = "disconnected";
  for (const controller of running.values()) controller.abort();
  chunks.clear();
  releasing = driver.release();
  if (native) { const port = native; native = undefined; try { port.disconnect(); } catch {} }
  if (!retry) retry = setTimeout(() => { retry = undefined; void connect(); }, 3000);
}
function complete(id: string, value: any) {
  // Remember completion without retaining arbitrarily large screenshots.
  completed.set(id, JSON.stringify(value).length < 256000 ? value : { type: "result", id, error: { code: "outcome_unknown", message: "Result was already delivered and is too large to retain; inspect state" } });
  while (completed.size > 128) completed.delete(completed.keys().next().value!);
  send(value);
}
async function execute(invocation: Invocation) {
  const id = invocation.id;
  if (completed.has(id)) { send(completed.get(id)); return; }
  if (running.has(id)) { send({ type: "accepted", id }); return; }
  const controller = new AbortController(); running.set(id, controller);
  let timeout: ReturnType<typeof setTimeout> | undefined;
  try {
    await ready; await releasing; engine ??= new Engine();
    invocation.operation = unpack(engine.validate(JSON.stringify(invocation.operation)));
    const metadata = unpack(engine.describe(JSON.stringify(invocation.operation)));
    if (!driver.capabilities().includes(metadata.capability)) failure("unsupported", `This extension does not support ${metadata.capability}`);
    if (!Number.isInteger(invocation.timeoutMs) || invocation.timeoutMs < 100 || invocation.timeoutMs > 120000) failure("invalid_params", "Invalid command timeout");
    if (running.size > 64) failure("busy", "Too many browser commands are in flight");
    timeout = setTimeout(() => controller.abort(), invocation.timeoutMs);
    const bypass = metadata.readOnly || ["dialog", "respond"].includes(invocation.operation.action);
    const queueKey = invocation.target?.tabId ?? "browser";
    const previous = bypass ? Promise.resolve() : queues.get(queueKey) ?? Promise.resolve();
    const action = previous.catch(() => {}).then(async () => {
      if (controller.signal.aborted) failure("cancelled", "Cancelled before execution");
      send({ type: "accepted", id });
      return await driver.execute(invocation, controller.signal);
    });
    if (!bypass) { const settled = action.then(() => {}, () => {}); queues.set(queueKey, settled); void settled.finally(() => { if (queues.get(queueKey) === settled) queues.delete(queueKey); }); }
    const value = await action;
    complete(id, { type: "result", id, value });
  } catch (error) { complete(id, { type: "result", id, error: errorData(error) }); }
  finally { if (timeout) clearTimeout(timeout); running.delete(id); }
}
function incoming(message: any) {
  if (message?.type === "chunk") {
    const now = Date.now();
    for (const [id, value] of chunks) if (now - value.created > 30000) chunks.delete(id);
    if (!Number.isInteger(message.index) || !Number.isInteger(message.total) || message.total < 1 || message.total > 48 || message.index < 0 || message.index >= message.total || typeof message.data !== "string" || message.data.length > 700000) { disconnect(); return; }
    let chunk = chunks.get(message.id);
    if (!chunk) { if (chunks.size >= 4) { disconnect(); return; } chunk = { pieces: [], total: message.total, created: now }; chunks.set(message.id, chunk); }
    if (chunk.total !== message.total || chunk.pieces[message.index]) { disconnect(); return; }
    chunk.pieces[message.index] = message.data;
    if (chunk.pieces.filter(Boolean).length === chunk.total) {
      chunks.delete(message.id);
      const data = chunk.pieces.map(piece => Uint8Array.from(atob(piece), char => char.charCodeAt(0)));
      const total = data.reduce((sum, chunk) => sum + chunk.length, 0);
      if (total > 24 * 1024 * 1024) { disconnect(); return; }
      const bytes = new Uint8Array(total); let offset = 0;
      for (const chunk of data) { bytes.set(chunk, offset); offset += chunk.length; }
      try { incoming(JSON.parse(new TextDecoder().decode(bytes))); } catch { disconnect(); }
    }
    return;
  }
  if (message?.type === "host_info") { mcpConfig = message.mcpConfig; }
  else if (message?.type === "bridge_status") { status = message.status; lastError = message.message ?? ""; }
  else if (message?.type === "welcome") { connectionId = message.connectionId; status = "connected"; lastError = ""; }
  else if (message?.type === "execute") void execute(message.invocation);
  else if (message?.type === "cancel") running.get(message.id)?.abort();
}
async function connect() {
  if (native || connecting) return;
  connecting = true;
  try {
    await ready; await releasing; engine ??= new Engine();
    const stored = await api.storage.local.get("instanceId");
    const instanceId = stored.instanceId ?? crypto.randomUUID();
    if (!stored.instanceId) await api.storage.local.set({ instanceId });
    const port = api.runtime.connectNative(NATIVE_HOST);
    native = port; status = "connecting";
    port.onMessage.addListener(incoming);
    port.onDisconnect.addListener(() => {
      // Reading lastError consumes Chromium's callback error.
      lastError = api.runtime.lastError?.message ?? "Browser MCP server is not running or the native host is not registered";
      if (native === port) disconnect();
    });
    port.postMessage({ type: "hello", hello: { protocol: PROTOCOL, instanceId, browser: browserKind, extensionId: api.runtime.id, version: api.runtime.getManifest().version, capabilities: driver.capabilities() } });
  } catch (error) { lastError = errorData(error).message; disconnect(); }
  finally { connecting = false; }
}

api.runtime.onMessage.addListener((message: any, sender: any, respond: (value: any) => void) => {
  if (sender.id === api.runtime.id && sender.tab && message?.channel === "dolores-page-engine") {
    ready.then(() => respond({ ok: true, value: pageEngines.invoke(message, sender) })).catch(error => respond({ ok: false, error: errorData(error) }));
    return true;
  }
  // UI messages are accepted only from this extension's own pages.
  if (sender.id !== api.runtime.id || !sender.url?.startsWith(api.runtime.getURL(""))) return;
  if (message?.type === "status") { respond({ status, connectionId, lastError, mcpConfig, browser: browserKind, capabilities: driver.capabilities() }); return; }
  if (message?.type === "reconnect") { if (retry) clearTimeout(retry); retry = undefined; disconnect(); void connect(); respond({ ok: true }); }
});
api.tabs.onRemoved.addListener((tabId: number) => pageEngines.releaseTab(tabId));
api.runtime.onStartup.addListener(() => { void connect(); });
api.runtime.onInstalled.addListener(() => {
  void connect();
  void api.permissions.contains({ origins: ["<all_urls>"] }).then((granted: boolean) => {
    if (!granted) return api.runtime.openOptionsPage();
  }).catch(() => {});
});
api.alarms.onAlarm.addListener((alarm: any) => { if (alarm.name === "dolores-browser-reconnect") void connect(); });
void api.alarms.create("dolores-browser-reconnect", { periodInMinutes: 1 });
void connect();
