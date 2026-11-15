import test, { before } from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import ts from "typescript";
import init, { Engine } from "../../../target/browser-mcp/wasm/dolores_browser_wasm.js";

// Compile the same TypeScript source as the extension build, using data URLs
// so unit tests do not depend on a particular platform's dist directory.
const moduleUrl = source => "data:text/javascript;base64," + Buffer.from(ts.transpileModule(source, { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext } }).outputText).toString("base64");
const protocol = moduleUrl(await readFile(new URL("../extension/src/shared/protocol.ts", import.meta.url), "utf8"));
const pageEngineSource = (await readFile(new URL("../extension/src/background/page-engine.ts", import.meta.url), "utf8")).replace('"../shared/protocol.js"', JSON.stringify(protocol));
const { PageEngines } = await import(moduleUrl(pageEngineSource));

before(async () => {
  await init({ module_or_path: await readFile(new URL("../../../target/browser-mcp/wasm/dolores_browser_wasm_bg.wasm", import.meta.url)) });
});
const unwrap = text => { const result = JSON.parse(text); if (!result.ok) throw Object.assign(new Error(result.error.message), result.error); return result.value; };
const raw = id => JSON.stringify({ documentId: id, url: "https://example.com", title: "Test", nodes: [{ id: "1", tag: "button", depth: 1, text: "Save", visible: true, disabled: false, value: null, checked: null }] });

test("actual WASM preserves live refs but rejects navigation and separate documents", () => {
  const engine = new Engine();
  const first = unwrap(engine.observe(raw("document-1"), JSON.stringify({action:"snapshot",interactive:true,format:"json"}))).nodes[0].reference;
  assert.equal(unwrap(engine.observe(raw("document-1"), JSON.stringify({action:"snapshot",interactive:true,format:"json"}))).nodes[0].reference, first);
  assert.equal(unwrap(engine.prepare("document-1", JSON.stringify({ action: "click", locator: first }))).locator, "node:1");
  const second = unwrap(engine.observe(raw("document-2"), JSON.stringify({action:"snapshot",interactive:true,format:"json"}))).nodes[0].reference;
  assert.notEqual(first, second);
  assert.throws(() => unwrap(engine.prepare("document-2", JSON.stringify({ action: "click", locator: first }))), { code: "stale_ref" });
  const independent = new Engine();
  unwrap(independent.observe(raw("another-frame"), JSON.stringify({action:"snapshot",interactive:true,format:"json"})));
  assert.throws(() => unwrap(independent.prepare("another-frame", JSON.stringify({ action: "click", locator: second }))), { code: "stale_ref" });
});

test("WASM rejects covered elements and malformed commands", () => {
  const engine = new Engine();
  assert.throws(() => unwrap(engine.actionability(JSON.stringify({ connected: true, visible: true, enabled: true, hit: false, covering: "dialog", x: 10, y: 10 }))), { code: "obscured" });
  assert.throws(() => unwrap(engine.validate(JSON.stringify({ action: "snapshot", maxNodes: 999999 }))), /Snapshot bounds/);
  assert.throws(() => engine.validate(JSON.stringify({ action: "click", locator: "button", unexpected: true })), /unknown field/);
  assert.equal(unwrap(engine.key("Control+Shift+a")).modifiers, 10);
  assert.equal(unwrap(engine.describe(JSON.stringify({ action: "evaluate", expression: "alert(1)" }))).readOnly, false);
});

test("background page registries isolate frames and invalidate refs on navigation, eviction and restart", () => {
  const documentId = "a".repeat(32), nextDocument = "b".repeat(32);
  const sender = frameId => ({ tab: { id: 1 }, frameId });
  const invoke = (pages, frameId, method, args, id = documentId) => pages.invoke({ documentId: id, method, args }, sender(frameId));
  let freed = 0;
  const pages = new PageEngines(() => {
    const engine = new Engine(), free = engine.free.bind(engine);
    engine.free = () => { freed++; free(); };
    return engine;
  });
  const snapshot = (frameId, id = documentId) => invoke(pages, frameId, "observe", [raw(id), JSON.stringify({action:"snapshot",interactive:true,format:"json"})], id).nodes[0].reference;
  const prepare = (frameId, reference, id = documentId) => invoke(pages, frameId, "prepare", [JSON.stringify({ action: "click", locator: reference })], id);
  const first = snapshot(0);
  assert.equal(snapshot(0), first);
  snapshot(1);
  assert.throws(() => prepare(1, first), { code: "stale_ref" });
  snapshot(0, nextDocument);
  assert.throws(() => prepare(0, first, nextDocument), { code: "stale_ref" });
  for (let frame = 2; frame < 132; frame++) snapshot(frame);
  const newReference = snapshot(0);
  assert.notEqual(newReference, first);
  assert.throws(() => prepare(0, first), { code: "stale_ref" });
  const restarted = new PageEngines(() => new Engine());
  invoke(restarted, 0, "observe", [raw(documentId), JSON.stringify({action:"snapshot",interactive:true,format:"json"})]);
  assert.throws(() => invoke(restarted, 0, "prepare", [JSON.stringify({ action: "click", locator: newReference })]), { code: "stale_ref" });
  pages.releaseTab(1); restarted.releaseTab(1);
  assert.equal(freed, 134, "every allocated WASM registry was freed");
  assert.throws(() => invoke(pages, 0, "free", []), { code: "invalid_params" });
});
