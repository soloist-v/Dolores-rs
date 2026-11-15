import test from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { mkdtemp, mkdir, copyFile, readFile, writeFile, rm, cp } from "node:fs/promises";
import { tmpdir } from "node:os";
import { resolve, join } from "node:path";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chromium } from "playwright";
import { McpClient, waitFor } from "./helpers.mjs";
import { exerciseObservations } from "./observations.mjs";
const observationFixture = await readFile(new URL("../../../crates/dolores-browser/tests/fixtures/observations.html", import.meta.url), "utf8");

const workspace = resolve(import.meta.dirname, "../../..");
const extension = resolve(process.env.DOLORES_BROWSER_EXTENSION ?? join(workspace, "dist/browser-mcp/extensions/chrome"));
const hostBinary = resolve(process.env.DOLORES_BROWSER_HOST ?? join(workspace, "target/debug/dolores-browser-mcp"));
const manifestKey = JSON.parse(await readFile(join(extension, "manifest.json"), "utf8")).key;
const identity = [...createHash("sha256").update(Buffer.from(manifestKey, "base64")).digest().subarray(0, 16)].map(byte => String.fromCharCode(97 + (byte >> 4), 97 + (byte & 15))).join("");

test("real Chromium extension -> native messaging -> Rust MCP -> Rust/WASM page control", { timeout: 180000, skip: process.platform !== "linux" && "Native host registrations are isolated for Linux in this test" }, async t => {
  const directory = await mkdtemp(join(tmpdir(), "dolores-browser-e2e-"));
  let context, mcp, server;
  t.after(async () => { await context?.close(); await mcp?.stop(); if (server) await new Promise(resolve => server.close(resolve)); await rm(directory, { recursive: true, force: true }); });
  const home = join(directory, "home"), data = join(directory, "state"), profile = join(directory, "profile");
  const binary = join(directory, "bin/dolores-browser-mcp");
  await mkdir(join(directory, "bin"), { recursive: true });
  await mkdir(home, { recursive: true });
  await copyFile(hostBinary, binary);
  for (const name of ["google-chrome", "chromium", "google-chrome-for-testing"]) {
    const registration = spawnSync(binary, ["register-host", "--browser", "chrome", "--extension-id", identity, "--data-dir", data, "--manifest-dir", join(home, ".config", name, "NativeMessagingHosts")], { encoding: "utf8" });
    assert.equal(registration.status, 0, registration.stderr);
  }
  const profileRegistration = spawnSync(binary, ["register-host", "--browser", "chrome", "--extension-id", identity, "--data-dir", data, "--manifest-dir", join(profile, "NativeMessagingHosts")], { encoding: "utf8" });
  assert.equal(profileRegistration.status, 0, profileRegistration.stderr);
  // A restrictive page/content-script environment must not need WASM at all.
  // Inject this before our normal loader, leaving the background untouched.
  const fixtureExtension = join(directory, "extension");
  await cp(extension, fixtureExtension, { recursive: true });
  const manifest = JSON.parse(await readFile(join(fixtureExtension, "manifest.json"), "utf8"));
  manifest.content_scripts.unshift({ matches: ["<all_urls>"], js: ["no-page-wasm.js"], all_frames: true, run_at: "document_start", match_about_blank: true });
  await writeFile(join(fixtureExtension, "manifest.json"), JSON.stringify(manifest));
  await writeFile(join(fixtureExtension, "no-page-wasm.js"), `for (const method of ["compile", "compileStreaming", "instantiate", "instantiateStreaming"]) WebAssembly[method] = () => { throw new WebAssembly.CompileError("Page WASM disabled for regression test"); };`);
  server = createServer((request, response) => {
    if (request.url === "/observations") { response.setHeader("Content-Type","text/html; charset=utf-8"); response.end(observationFixture); return; }
    if (request.url === "/blocked") { response.end("original"); return; }
    response.setHeader("Content-Type", "text/html");
    if (request.url === "/strict") {
      response.setHeader("Content-Security-Policy", "default-src 'self'; script-src 'none'; object-src 'none'");
      response.end('<h1>Strict page</h1><label for="strict-input">Strict input</label><input id="strict-input">'); return;
    }
    if (request.url === "/frame") { response.end('<button id="frame-button" onclick="this.textContent=\'Frame clicked\'">Frame action</button>'); return; }
    if (request.url === "/next") { response.end("<h1>Next document</h1><button>New button</button>"); return; }
    response.end(`<!doctype html><html><head><title>Browser MCP fixture</title></head><body>
      <h1>Browser fixture</h1><button id="increment" onclick="document.querySelector('#count').textContent=String(++window.count); window.lastTrusted=event.isTrusted">Increment</button><span id="count">0</span>
      <label for="email">Email</label><input id="email"><input id="checked" type="checkbox"><select id="choice"><option value="a">Alpha</option><option value="b">Beta</option></select>
      <input id="file" type="file"><iframe src="/frame"></iframe><div id="shadow"></div><div id="later"></div>
      <div id="overlay" style="display:none;position:fixed;inset:0;background:#fff;z-index:1000"></div>
      <script>window.count=0;const shadowButton=document.createElement('button');shadowButton.id='shadow-button';shadowButton.textContent='Shadow action';shadowButton.onclick=()=>{shadowButton.textContent='Shadow clicked'};document.querySelector('#shadow').attachShadow({mode:'open'}).append(shadowButton);</script>
      </body></html>`);
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  const url = `http://127.0.0.1:${server.address().port}`;
  context = await chromium.launchPersistentContext(profile, {
    channel: "chromium", headless: true,
    env: { ...process.env, HOME: home, XDG_CONFIG_HOME: join(home, ".config"), DOLORES_BROWSER_DATA_DIR: data },
    args: ["--no-sandbox", `--disable-extensions-except=${fixtureExtension}`, `--load-extension=${fixtureExtension}`],
  });
  const errors = [];
  context.on("weberror", error => errors.push(error.error().message));
  const options = await context.newPage();
  await options.goto(`chrome-extension://${identity}/ui/index.html`);
  await waitFor(async () => (await options.locator("#status").innerText()).includes("waiting_for_server"));
  assert.ok(!(await options.locator("#error").innerText()).includes("Native host has exited"));
  // The browser may start first; the existing native relay must connect when
  // the server appears, without requiring a reload or manual Reconnect.
  await waitFor(async () => !(await options.locator("#copy-config").isDisabled()));
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  await options.getByRole("button", { name: "Copy configuration" }).click();
  await waitFor(async () => (await options.locator("#copy-result").innerText()) === "Copied");
  const copied = await options.evaluate(() => navigator.clipboard.readText());
  assert.equal(copied, await options.locator("#mcp-config").inputValue());
  const configuration = JSON.parse(copied).mcpServers["dolores-browser"];
  assert.equal(configuration.command, binary);
  assert.deepEqual(configuration.args, ["serve", "--data-dir", data, "--profiles", "all"]);
  assert.equal(await options.locator("#profile").count(), 0);
  mcp = await new McpClient(configuration).start();
  const firstPage = await mcp.rpc("tools/list", {});
  assert.ok(firstPage.nextCursor, "tool catalog is paginated");
  const secondPage = await mcp.rpc("tools/list", { cursor: firstPage.nextCursor });
  assert.ok(secondPage.tools.some(tool => tool.name === "browser_snapshot"));
  let connection;
  try { connection = await waitFor(async () => (await mcp.call("browser_connections")).connections.find(connection => connection.browser === "chrome" && connection.instanceId)); }
  catch (error) { throw new Error(`${error.message}; UI: ${await options.locator("body").innerText()}; MCP: ${mcp.stderr}; errors: ${errors.join("; ")}`); }
  const opened = await mcp.call("browser_new_tab", { connection: connection.id, url, active: true });
  const target = { connection: connection.id, tabId: opened.tabId };
  const observationTab=await mcp.call("browser_new_tab",{connection:connection.id,url:url+"/observations",active:false});
  const observationTarget={connection:connection.id,tabId:observationTab.tabId};
  const cursor=await exerciseObservations((action,args)=>mcp.call("browser_"+action,{...observationTarget,...args}));
  await mcp.call("browser_evaluate",{...observationTarget,expression:"document.querySelector('#long').textContent='changed'"});
  assert.equal((await mcp.raw("browser_read",{...observationTarget,locator:'#long',maxChars:1024,cursor})).structuredContent.error.code,'stale_cursor');
  await mcp.call("browser_close_tab",observationTarget);
  const snapshot = await mcp.call("browser_snapshot", { ...target, interactive: true, format: "json" });
  assert.equal(snapshot.source, "semantic_dom");
  const button = snapshot.nodes.find(node => node.name === "Increment"); assert.ok(button);
  await mcp.call("browser_click", { ...target, locator: button.reference });
  assert.equal((await mcp.call("browser_read", { ...target, locator: "#count" })).value, "1");
  assert.equal((await mcp.call("browser_evaluate", { ...target, expression: "window.lastTrusted" })).value, true);
  await mcp.call("browser_fill", { ...target, locator: "#email", text: "hello" });
  await mcp.call("browser_type", { ...target, locator: "#email", text: " world" });
  assert.equal((await mcp.call("browser_read", { ...target, locator: "#email", format: "value" })).value, "hello world");
  await mcp.call("browser_press", { ...target, locator: "#email", key: "Control+a" });
  await mcp.call("browser_type", { ...target, locator: "#email", text: "replacement" });
  assert.equal((await mcp.call("browser_read", { ...target, locator: "#email", format: "value" })).value, "replacement");
  await mcp.call("browser_check", { ...target, locator: "#checked", checked: true });
  await mcp.call("browser_select", { ...target, locator: "#choice", values: ["b"] });
  assert.equal((await mcp.call("browser_read", { ...target, locator: "#choice", format: "value" })).value, "b");
  await mcp.call("browser_evaluate", { ...target, expression: "document.querySelector('#overlay').style.display='block'" });
  const covered = await mcp.raw("browser_click", { ...target, locator: button.reference });
  assert.equal(covered.structuredContent.error.code, "obscured");
  await mcp.call("browser_evaluate", { ...target, expression: "document.querySelector('#overlay').style.display='none'" });
  const frames = await mcp.call("browser_frames", target);
  const frame = frames.frames.find(frame => frame.url.endsWith("/frame")); assert.ok(frame);
  const frameTarget = { ...target, frameId: frame.frameId };
  const frameSnapshot = await mcp.call("browser_snapshot", { ...frameTarget, interactive: true, format: "json" });
  await mcp.call("browser_click", { ...frameTarget, locator: frameSnapshot.nodes.find(node => node.name === "Frame action").reference });
  assert.equal((await mcp.call("browser_read", { ...frameTarget, locator: "#frame-button" })).value, "Frame clicked");
  const wrongFrame = await mcp.raw("browser_click", { ...target, locator: frameSnapshot.nodes[0].reference });
  assert.equal(wrongFrame.structuredContent.error.code, "stale_ref");
  const shadow = snapshot.nodes.find(node => node.name === "Shadow action"); assert.ok(shadow);
  await mcp.call("browser_click", { ...target, locator: shadow.reference });
  assert.equal((await mcp.call("browser_read", { ...target, locator: "#shadow >>> #shadow-button" })).value, "Shadow clicked");
  await mcp.call("browser_evaluate", { ...target, expression: "setTimeout(()=>{document.querySelector('#later').textContent='Ready now'},100); true" });
  await mcp.call("browser_wait", { ...target, text: "Ready now", timeoutMs: 2000 });
  const upload = join(directory, "large upload.txt");
  await writeFile(upload, Buffer.alloc(2 * 1024 * 1024, "a"));
  await mcp.call("browser_upload", { ...target, locator: "#file", files: [upload] });
  assert.equal((await mcp.call("browser_evaluate", { ...target, expression: "document.querySelector('#file').files[0].size" })).value, 2 * 1024 * 1024);
  await mcp.call("browser_storage", { ...target, mode: "set", key: "test", value: "stored" });
  assert.equal((await mcp.call("browser_storage", { ...target, mode: "get", key: "test" })).value, "stored");
  await mcp.call("browser_cookies", { connection: connection.id, mode: "set", cookie: { url, name: "browser-test", value: "cookie" } });
  assert.ok((await mcp.call("browser_cookies", { connection: connection.id, mode: "get", url })).cookies.some(cookie => cookie.name === "browser-test"));
  await mcp.call("browser_network", { ...target, mode: "start" });
  await mcp.call("browser_console", { ...target, mode: "start" });
  await mcp.call("browser_intercept", { ...target, patterns: ["*blocked*"] });
  const fetched = mcp.call("browser_evaluate", { ...target, expression: "fetch('/blocked').then(response=>response.text())" });
  const paused = await waitFor(async () => (await mcp.call("browser_network", target)).entries.find(entry => entry.method === "Fetch.requestPaused"));
  await mcp.call("browser_respond", { ...target, requestId: paused.params.requestId, decision: "fulfill", response: { responseCode: 200, body: Buffer.from("intercepted").toString("base64") } });
  assert.equal((await fetched).value, "intercepted");
  await mcp.call("browser_intercept", { ...target, patterns: [] });
  await mcp.call("browser_evaluate", { ...target, expression: "console.log('from browser MCP'); true" });
  assert.ok((await mcp.call("browser_console", target)).entries.some(entry => JSON.stringify(entry).includes("from browser MCP")));
  const image = await mcp.raw("browser_screenshot", { ...target, fullPage: true });
  assert.equal(image.content[0].type, "image");
  assert.equal(image.content[0].mimeType, "image/png");
  assert.ok(!("data" in image.structuredContent), "image data is not duplicated as text");
  await mcp.call("browser_navigate", { ...target, url: url + "/next" });
  const stale = await mcp.raw("browser_click", { ...target, locator: button.reference });
  assert.equal(stale.structuredContent.error.code, "stale_ref");
  await mcp.call("browser_close_tab", target);
  assert.ok(!(await mcp.call("browser_tabs", { connection: connection.id })).tabs.some(tab => tab.tabId === opened.tabId));
  const strictTab = await mcp.call("browser_new_tab", { connection: connection.id, url: url + "/strict", active: true });
  const strictTarget = { connection: connection.id, tabId: strictTab.tabId };
  assert.ok((await mcp.call("browser_snapshot", { ...strictTarget, interactive: true, format: "json" })).nodes.some(node => node.name === "Strict input"));
  await mcp.call("browser_fill", { ...strictTarget, locator: "#strict-input", text: "Works without page WASM" });
  assert.equal((await mcp.call("browser_read", { ...strictTarget, locator: "#strict-input", format: "value" })).value, "Works without page WASM");
  await mcp.call("browser_close_tab", strictTarget);
  assert.deepEqual(errors, []);
  await mcp.stop(); mcp = undefined;
  // A server restart uses the same copied config and persistent extension
  // identity; the browser reconnects without manual input or a reload.
  await waitFor(async () => (await options.locator("#status").innerText()).includes("waiting_for_server"));
  mcp = await new McpClient(configuration).start();
  const reconnected = await waitFor(async () => (await mcp.call("browser_connections")).connections.find(item => item.instanceId === connection.instanceId));
  assert.notEqual(reconnected.id, connection.id);
  assert.equal(await options.locator("#mcp-config").inputValue(), copied);
});
