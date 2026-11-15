import test from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { mkdtemp, mkdir, copyFile, writeFile, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { resolve, join } from "node:path";
import { spawn, spawnSync } from "node:child_process";
import { firefox } from "playwright";
import { McpClient, waitFor } from "./helpers.mjs";
import { exerciseObservations } from "./observations.mjs";
const observationFixture=await readFile(new URL("../../../crates/dolores-browser/tests/fixtures/observations.html",import.meta.url),"utf8");

const workspace = resolve(import.meta.dirname, "../../..");
const extension = resolve(process.env.DOLORES_FIREFOX_EXTENSION ?? join(workspace, "dist/browser-mcp/extensions/firefox"));
const hostBinary = resolve(process.env.DOLORES_BROWSER_HOST ?? join(workspace, "target/debug/dolores-browser-mcp"));
const firefoxBinary = process.env.DOLORES_FIREFOX_BINARY ?? firefox.executablePath();
// Playwright-patched Firefox can leave browsingContext.activate unsettled.
// Text/control workflows run in background tabs by default, matching the API default.
const nativeActive = process.env.DOLORES_FIREFOX_NATIVE_ACTIVATION === "1";

test("real Firefox extension and native BiDi share the Rust control model", { timeout: 180000, skip: process.platform !== "linux" && "Native host registrations are isolated for Linux in this test" }, async t => {
  const directory = await mkdtemp(join(tmpdir(), "dolores-firefox-e2e-"));
  let browser, mcp, server;
  t.after(async () => {
    browser?.kill(); await mcp?.stop();
    if (server) await new Promise(resolve => server.close(resolve));
    await rm(directory, { recursive: true, force: true });
  });
  const home = join(directory, "home"), data = join(directory, "state"), profile = join(directory, "profile"), binary = join(directory, "bin/dolores-browser-mcp");
  await mkdir(join(directory, "bin"), { recursive: true }); await mkdir(home, { recursive: true }); await mkdir(profile, { recursive: true });
  await copyFile(hostBinary, binary);
  const registration = spawnSync(binary, ["register-host", "--browser", "firefox", "--extension-id", "browser-mcp@dolores.app", "--data-dir", data, "--manifest-dir", join(home, ".mozilla/native-messaging-hosts")], { encoding: "utf8" });
  assert.equal(registration.status, 0, registration.stderr);
  await writeFile(join(profile, "user.js"), 'user_pref("browser.shell.checkDefaultBrowser", false);\nuser_pref("browser.startup.homepage_override.mstone", "ignore");\n');
  mcp = await new McpClient(binary, data).start();
  let browserOutput = "";
  browser = spawn(firefoxBinary, [...(process.env.DOLORES_FIREFOX_HEADLESS === "0" ? [] : ["--headless"]), "--no-remote", "--profile", profile, "--remote-debugging-port", "0"], { env: { ...process.env, HOME: home, DOLORES_BROWSER_DATA_DIR: data, MOZ_DISABLE_CONTENT_SANDBOX: "1" }, stdio: ["ignore", "pipe", "pipe"] });
  browser.stderr.on("data", data => { browserOutput += data; }); browser.stdout.on("data", data => { browserOutput += data; });
  const endpoint = await waitFor(() => browserOutput.match(/WebDriver BiDi listening on (ws:\/\/[^\s]+)/)?.[1], 20000).catch(error => { throw new Error(error.message + ": " + browserOutput); });
  const bidi = await mcp.call("browser_connect_bidi", { url: endpoint.replace(/\/$/, "") + "/session" });
  const raw = (method, params) => mcp.call("browser_bidi", { connection: bidi.id, tabId: "unused", method, params });
  await raw("webExtension.install", { extensionData: { type: "path", path: extension } });
  const extensionConnection = await waitFor(async () => (await mcp.call("browser_connections")).connections.find(connection => connection.driver === "extension" && connection.browser === "firefox"), 20000).catch(error => { throw new Error(error.message + ": " + browserOutput); });
  assert.ok(!extensionConnection.capabilities.includes("debugger"));
  server = createServer((request, response) => {
    if (request.url === "/observations") { response.setHeader("Content-Type","text/html; charset=utf-8"); response.end(observationFixture); return; }
    if (request.url === "/blocked") { response.end("original"); return; }
    response.setHeader("Content-Type", "text/html");
    if (request.url === "/frame") { response.end('<button id="child" onclick="this.textContent=\'Changed frame\'">Child action</button>'); return; }
    response.end('<!doctype html><h1>Firefox fixture</h1><button id="button" onclick="this.textContent=\'Clicked\';window.wasTrusted=event.isTrusted">Click me</button><label for="input">Name</label><input id="input"><input id="file" type="file"><iframe src="/frame"></iframe>');
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  const url = `http://127.0.0.1:${server.address().port}`;
  for (const connection of [extensionConnection.id,bidi.id]) {
    console.log("Observation driver",connection===bidi.id ? "bidi" : "extension");
    let opened;
    try {opened=await mcp.call("browser_new_tab",{connection,url:url+"/observations",active:connection===bidi.id ? nativeActive : true});}
    catch(error) {error.message+="; driver="+(connection===bidi.id ? "bidi" : "extension")+"; tabs="+JSON.stringify(await mcp.call("browser_tabs",{connection}).catch(e=>e.message))+"; browser="+browserOutput;throw error;}

    const target={connection,tabId:opened.tabId};
    await exerciseObservations((action,args)=>mcp.call("browser_"+action,{...target,...args}));
    await mcp.call("browser_close_tab",target);
  }
  const extensionTab = await mcp.call("browser_new_tab", { connection: extensionConnection.id, url, active: true });
  const extTarget = { connection: extensionConnection.id, tabId: extensionTab.tabId };
  const extSnapshot = await mcp.call("browser_snapshot", { ...extTarget, interactive: true, format: "json" });
  const extButton = extSnapshot.nodes.find(node => node.name === "Click me"); assert.ok(extButton);
  const clicked = await mcp.call("browser_click", { ...extTarget, locator: extButton.reference });
  assert.equal(clicked.inputMode, "dom");
  assert.equal((await mcp.call("browser_read", { ...extTarget, locator: "#button" })).value, "Clicked");
  await mcp.call("browser_fill", { ...extTarget, locator: "#input", text: "Firefox extension" });
  assert.equal((await mcp.call("browser_read", { ...extTarget, locator: "#input", format: "value" })).value, "Firefox extension");
  const unsupported = await mcp.raw("browser_evaluate", { ...extTarget, expression: "1+1" });
  assert.equal(unsupported.structuredContent.error.code, "unsupported");
  const bidiTab = await mcp.call("browser_new_tab", { connection: bidi.id, url, active: nativeActive });
  const target = { connection: bidi.id, tabId: bidiTab.tabId };
  assert.ok((await mcp.call("browser_tabs", { connection: bidi.id })).tabs.some(tab => tab.tabId === bidiTab.tabId));
  const snapshot = await mcp.call("browser_snapshot", { ...target, interactive: true, format: "json" });
  const button = snapshot.nodes.find(node => node.name === "Click me"); assert.ok(button);
  await mcp.call("browser_click", { ...target, locator: button.reference });
  assert.equal((await mcp.call("browser_evaluate", { ...target, expression: "window.wasTrusted" })).value, true);
  await mcp.call("browser_fill", { ...target, locator: "#input", text: "BiDi" });
  await mcp.call("browser_press", { ...target, locator: "#input", key: "Control+a" });
  await mcp.call("browser_type", { ...target, locator: "#input", text: "Replaced" });
  assert.equal((await mcp.call("browser_read", { ...target, locator: "#input", format: "value" })).value, "Replaced");
  const frames = await mcp.call("browser_frames", target);
  const child = frames.frames.find(frame => frame.url.endsWith("/frame")); assert.ok(child);
  const childTarget = { ...target, frameId: child.frameId };
  const childSnapshot = await mcp.call("browser_snapshot", { ...childTarget, interactive: true, format: "json" });
  await mcp.call("browser_fill", { ...target, locator: "#input", text: "Still same tab" });
  assert.ok(childSnapshot.nodes.some(node => node.name === "Child action"));
  const upload = join(directory, "upload.txt"); await writeFile(upload, "BiDi file upload");
  await mcp.call("browser_upload", { ...target, locator: "#file", files: [upload] });
  assert.equal((await mcp.call("browser_evaluate", { ...target, expression: "document.querySelector('#file').files[0].name" })).value, "upload.txt");
  const screenshot = await mcp.raw("browser_screenshot", { ...target, fullPage: true });
  assert.equal(screenshot.content[0].type, "image");
  await mcp.call("browser_cookies", { ...target, mode: "set", cookie: { url, name: "bidi-test", value: "cookie", path: "/" } });
  assert.ok((await mcp.call("browser_cookies", { ...target, mode: "get", url })).cookies.some(cookie => cookie.name === "bidi-test" && cookie.value === "cookie"));
  await mcp.call("browser_network", { ...target, mode: "start" });
  await mcp.call("browser_console", { ...target, mode: "start" });
  await mcp.call("browser_intercept", { ...target, patterns: [url + "/blocked"] });
  const fetched = mcp.call("browser_evaluate", { ...target, expression: "fetch('/blocked').then(response=>response.text())" });
  const paused = await waitFor(async () => (await mcp.call("browser_network", target)).entries.find(entry => entry.method === "network.beforeRequestSent" && entry.params.isBlocked));
  await mcp.call("browser_respond", { ...target, requestId: paused.params.request.request, decision: "fulfill", response: { statusCode: 200, body: { type: "string", value: "BiDi intercepted" } } });
  assert.equal((await fetched).value, "BiDi intercepted");
  await mcp.call("browser_intercept", { ...target, patterns: [] });
  await mcp.call("browser_evaluate", { ...target, expression: "console.log('BiDi console'); true" });
  assert.ok((await mcp.call("browser_console", target)).entries.some(entry => JSON.stringify(entry).includes("BiDi console")));
  await mcp.call("browser_close_tab", target); await mcp.call("browser_close_tab", extTarget);
  browser.kill();
  await waitFor(async () => !(await mcp.call("browser_connections")).connections.some(connection => connection.browser === "firefox"));
});
