import test from "node:test";
import assert from "node:assert/strict";
import { chromium } from "playwright";
import { spawn } from "node:child_process";
import { setTimeout as delay } from "node:timers/promises";
import { createFixture, installFixture } from "./fixtures.mjs";

const url = "http://127.0.0.1:1477";
let browser, server;
test.before(async () => {
  server = spawn(
    process.execPath,
    [
      "node_modules/vite/bin/vite.js",
      "preview",
      "--host",
      "127.0.0.1",
      "--port",
      "1477",
      "--strictPort",
    ],
    { stdio: "pipe" },
  );
  let output = "";
  server.stderr.on("data", (chunk) => (output += chunk));
  for (let i = 0; i < 100; i++) {
    try {
      if ((await fetch(url)).ok) break;
    } catch {}
    await delay(100);
    if (i === 99) throw Error(`Preview failed: ${output}`);
  }
  browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
});
test.after(async () => {
  await browser?.close();
  server?.kill();
});
async function until(predicate) {
  for (let i = 0; i < 100; i++) {
    if (await predicate()) return;
    await delay(50);
  }
  assert.fail("Timed out waiting for agents");
}
function node(id, parent, title, activity) {
  return {
    id,
    parent_id: parent,
    title,
    activity,
    lifecycle: activity === "closed" ? "closed" : "open",
    current_run_id: `run-${id}`,
    task: {
      origin: parent ? "delegation" : "user",
      message_id: `task-${id}`,
      summary: `Task for ${title}`,
      truncated: false,
    },
    can_send: false,
    can_wait: false,
    can_close: false,
  };
}
function row(id, sessionId, content) {
  return {
    id,
    sessionId,
    partIndex: 0,
    ts: "",
    kind: "assistant",
    role: "assistant",
    content,
    status: "completed",
    metadata: {},
  };
}
async function open(t, wide = false) {
  const page = await browser.newPage({
    viewport: { width: wide ? 1050 : 480, height: 900 },
  });
  page.setDefaultTimeout(8000);
  t.after(() => page.close());
  const fixture = createFixture(),
    errors = await installFixture(page, fixture);
  const root = fixture.sessions[0].id;
  fixture.agentDirectories.set(root, {
    scope_id: "scope",
    self_id: root,
    revision: 1,
    next_cursor: null,
    agents: [
      node(root, null, "Coordinator", "joining_children"),
      node("research", root, "Research", "executing_tools"),
      node("checker", "research", "Checker", "awaiting_input"),
      node("old-child", root, "Previous work", "closed"),
    ],
  });
  fixture.sessions.push({
    ...fixture.sessions[0],
    id: "other-root",
    title: "Other session",
  });
  fixture.agentDirectories.set("other-root", {
    agents: [node("other-root", null, "Other task", "calling_model")],
  });
  fixture.timelines.set("research", [row(1, "research", "Research evidence")]);
  fixture.timelines.set("checker", [row(1, "checker", "Checker evidence")]);
  fixture.snapshots = new Map();
  await page.goto(url);
  await page.getByText("Demo project", { exact: true }).waitFor();
  await page
    .getByRole("button", { name: "Background agents", exact: true })
    .click();
  await page.locator(".agent-entry").first().waitFor();
  return { page, fixture, errors, root };
}
async function emit(page, sessionId, entityKind = "agent_activity") {
  await page.evaluate(
    (payload) => window.__emit("sidecar://data-changed", payload),
    { sessionId, entityKind },
  );
}

test("background entry groups all descendants, refreshes activity, and preserves the home draft", async (t) => {
  const { page, fixture, errors, root } = await open(t);
  const view = page.getByRole("region", {
    name: "Background agents",
    exact: true,
  });
  await page.getByLabel("4 active agents", { exact: true }).waitFor();
  assert.equal(await view.locator(".agent-entry").count(), 5);
  await view.getByText("Task for Checker", { exact: true }).waitFor();
  const rows = await view.locator(".agent-entry").allTextContents();
  assert.ok(
    rows.findIndex((t) => t.includes("Research")) <
      rows.findIndex((t) => t.includes("Checker")),
  );
  fixture.agentDirectories.get(root).agents[1].activity = "awaiting_messages";
  await emit(page, "research");
  await view.getByText("Waiting for messages", { exact: true }).waitFor();
  const before = fixture.requests.filter(
    (r) => r.operation === "agent_overview",
  ).length;
  await page.evaluate(() => window.__reconnect());
  await until(
    () =>
      fixture.requests.filter((r) => r.operation === "agent_overview").length >
      before,
  );
  await view
    .getByRole("button", { name: /Research.*Task for Research/s })
    .click();
  await view.getByText("Research evidence", { exact: true }).waitFor();
  assert.equal(await view.locator(".agent-entry").first().isVisible(), false);
  await view
    .getByRole("button", { name: "Back to agent list", exact: true })
    .click();
  await view
    .getByRole("textbox", { name: "Search agents", exact: true })
    .fill("Checker");
  await until(async () => (await view.locator(".agent-entry").count()) === 4);
  await view
    .getByRole("textbox", { name: "Search agents", exact: true })
    .fill("");
  await page.getByRole("button", { name: "Back", exact: true }).click();
  const editor = page.getByRole("textbox", { name: "Message", exact: true });
  await editor.fill("Keep this draft while observing");
  await page
    .getByRole("button", { name: "Background agents", exact: true })
    .click();
  await page.getByRole("button", { name: "Back", exact: true }).click();
  assert.equal(await editor.textContent(), "Keep this draft while observing");
  assert.equal(
    fixture.requests.filter((r) =>
      ["open_session", "send_user_input"].includes(r.operation),
    ).length,
    0,
  );
  assert.deepEqual(errors, []);
});

test("agent conversation follows streamed text and reasoning, hands off atomically, and loads complete history", async (t) => {
  const { page, fixture, errors } = await open(t, true);
  const id = "research";
  fixture.timelines.set(
    id,
    Array.from({ length: 100 }, (_, i) =>
      row(
        i + 101,
        id,
        `Agent row ${i + 101}\n\n${"Evidence details. ".repeat(12)}`,
      ),
    ),
  );
  fixture.olderCursors.set(id, "history-before-101");
  fixture.olderPages.set("history-before-101", {
    items: Array.from({ length: 100 }, (_, i) =>
      row(i + 1, id, `Earlier agent row ${i + 1}`),
    ),
    olderCursor: null,
  });
  fixture.snapshots.set(id, {
    sessionId: id,
    generation: "store",
    historyRevision: 0,
    asOfCommit: 1,
    upperSeq: 200,
  });
  fixture.previews.set(id, {
    sessionId: id,
    parts: [
      { kind: "reasoning", text: "Visible live reasoning" },
      { kind: "text", text: "Live agent output" },
    ],
    cursor: "work-a:1",
    reset: true,
  });
  const view = page.locator(".agent-management");
  await view
    .getByRole("button", { name: /Research.*Task for Research/s })
    .click();
  const conversation = page.getByRole("region", {
    name: "Agent conversation",
    exact: true,
  });
  await conversation.getByText("Live agent output", { exact: true }).waitFor();
  await conversation
    .getByText("Visible live reasoning", { exact: true })
    .waitFor();
  await conversation.locator(".thinking-summary").click();
  const viewport = conversation.locator(".timeline-viewport");
  await until(() =>
    viewport.evaluate(
      (el) => el.scrollHeight - el.scrollTop - el.clientHeight < 90,
    ),
  );
  assert.ok((await conversation.locator("article").count()) < 100);
  await viewport.hover();
  await page.mouse.wheel(0, -1800);
  await conversation
    .getByRole("button", { name: "Enable auto-follow", exact: true })
    .waitFor();
  const position = await viewport.evaluate((el) => el.scrollTop);
  fixture.previews.set(id, {
    sessionId: id,
    parts: [{ kind: "text", text: " plus more evidence" }],
    cursor: "work-a:2",
    reset: false,
  });
  await emit(page, id, "stream_chunk");
  await until(() =>
    fixture.requests.some(
      (r) =>
        r.operation === "agent_conversation" && r.args.cursor === "work-a:1",
    ),
  );
  await delay(180);
  assert.ok(
    Math.abs((await viewport.evaluate((el) => el.scrollTop)) - position) < 40,
  );
  await conversation
    .getByRole("button", { name: "Enable auto-follow", exact: true })
    .click();
  const finalText = "Live agent output plus more evidence";
  await conversation.getByText(finalText, { exact: true }).waitFor();
  fixture.timelines.get(id).push(row(201, id, finalText));
  fixture.snapshots.get(id).asOfCommit = 2;
  fixture.snapshots.get(id).upperSeq = 201;
  fixture.previews.set(id, {
    sessionId: id,
    parts: [],
    cursor: null,
    reset: true,
  });
  await emit(page, id, "stream_chunk");
  await conversation
    .locator(
      '[data-sidecar-message-key="conversation:research:201:assistant:0"]',
    )
    .waitFor();
  assert.equal(
    await conversation.locator('[data-sidecar-message-key^="stream:"]').count(),
    0,
  );
  assert.equal(
    await conversation.getByText(finalText, { exact: true }).count(),
    1,
  );
  await viewport.hover();
  await page.mouse.wheel(0, -100000);
  await until(() =>
    fixture.requests.some(
      (r) =>
        r.operation === "load_session_timeline_before" &&
        r.args.sessionId === id,
    ),
  );
  await until(
    async () =>
      (await conversation
        .getByText("Beginning of conversation", { exact: true })
        .count()) === 1,
  );
  await viewport.hover();
  await page.mouse.wheel(0, -100000);
  await conversation
    .getByText("Earlier agent row 1", { exact: true })
    .waitFor();
  assert.equal(
    fixture.requests.filter((r) => r.operation === "open_session").length,
    0,
  );
  assert.deepEqual(errors, []);
  await page.screenshot({ path: "/tmp/dolores-background-agents.png" });
});

test("switching agents rejects late conversation responses", async (t) => {
  const { page, errors } = await open(t, true);
  let release, entered;
  const pending = new Promise((resolve) => (release = resolve)),
    received = new Promise((resolve) => (entered = resolve));
  t.after(() => release());
  await page.route("**/api/agent_conversation", async (route) => {
    if (route.request().postDataJSON().sessionId === "research") {
      entered();
      await pending;
    }
    await route.fallback();
  });
  const view = page.locator(".agent-management");
  await view
    .getByRole("button", { name: /Research.*Task for Research/s })
    .click();
  await received;
  await view
    .getByRole("button", { name: /Checker.*Task for Checker/s })
    .click();
  const conversation = page.getByRole("region", {
    name: "Agent conversation",
    exact: true,
  });
  await conversation.getByText("Checker evidence", { exact: true }).waitFor();
  const response = page.waitForResponse(
    (r) =>
      r.url().endsWith("/api/agent_conversation") &&
      r.request().postDataJSON().sessionId === "research",
  );
  release();
  await response;
  await delay(80);
  assert.equal(
    await conversation.getByText("Research evidence", { exact: true }).count(),
    0,
  );
  await conversation.getByText("Checker evidence", { exact: true }).waitFor();
  assert.deepEqual(errors, []);
});

test("agent filters and pagination retain global counts and select no stale query", async (t) => {
  const { page, fixture, errors } = await open(t, true);
  for (let i = 0; i < 21; i++)
    fixture.sessions.push({
      ...fixture.sessions[0],
      id: `idle-${i}`,
      title: `Idle session ${i}`,
    });
  await emit(page, null, "session_list");
  const view = page.locator(".agent-management");
  await view.getByText("Page 1 · 23 sessions", { exact: true }).waitFor();
  await view
    .getByRole("button", { name: "Next agent sessions", exact: true })
    .click();
  await view.getByText("Page 2 · 23 sessions", { exact: true }).waitFor();
  await page.getByLabel("4 active agents", { exact: true }).waitFor();
  await view
    .getByRole("checkbox", { name: "Active tasks", exact: true })
    .check();
  await view.getByText("Page 1 · 2 sessions", { exact: true }).waitFor();
  let release, entered;
  const pending = new Promise((resolve) => (release = resolve)),
    received = new Promise((resolve) => (entered = resolve));
  t.after(() => release());
  await page.route("**/api/agent_overview", async (route) => {
    if (route.request().postDataJSON().request.query === "Other") {
      entered();
      await pending;
    }
    await route.fallback();
  });
  const search = view.getByRole("textbox", {
    name: "Search agents",
    exact: true,
  });
  await search.fill("Other");
  await received;
  await search.fill("Checker");
  release();
  await view.getByText("Page 1 · 1 sessions", { exact: true }).waitFor();
  assert.equal(await view.locator(".agent-entry").count(), 4);
  assert.equal(await view.getByText("Other task", { exact: true }).count(), 0);
  assert.deepEqual(errors, []);
});
