import test from "node:test";
import assert from "node:assert/strict";
import { chromium } from "playwright";
import { spawn } from "node:child_process";
import { setTimeout as delay } from "node:timers/promises";
import { createFixture, installFixture } from "./fixtures.mjs";
const url = "http://127.0.0.1:1476";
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
      "1476",
      "--strictPort",
    ],
    { stdio: "pipe" },
  );
  let output = "";
  server.stderr.on("data", (chunk) => {
    output += chunk;
  });
  for (let i = 0; i < 100; i++) {
    try {
      if ((await fetch(url)).ok) break;
    } catch {}
    await delay(100);
    if (i === 99) throw new Error("Preview server failed: " + output);
  }
  browser = await chromium.launch({ headless: true, args: ["--no-sandbox"] });
});
test.after(async () => {
  await browser?.close();
  server?.kill();
});
test("recorded file changes stay above the composer while replies stream and load diffs on demand", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  const sessionId = fixture.sessions[0].id;
  const row = (id, runId, content) => ({
    id,
    sessionId,
    partIndex: 0,
    ts: new Date().toISOString(),
    kind: "message",
    role: "assistant",
    content,
    status: "completed",
    metadata: { run_id: runId },
  });
  fixture.timelines.set(sessionId, [
    row(11, "old", "Earlier result"),
    row(12, "current", "Current result"),
  ]);
  const changes = (runId, path) => ({
    runId,
    files: [
      {
        path,
        kind: "modified",
        additions: 1,
        deletions: 1,
        interrupted: false,
      },
    ],
    additions: 1,
    deletions: 1,
    unsettledCount: 0,
  });
  fixture.fileChanges.set(sessionId, [changes("old", "old.rs")]);
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  const cards = page.getByLabel("Recorded file changes", { exact: true });
  await cards.first().waitFor();
  assert.equal(await cards.count(), 1);
  assert.equal(
    fixture.requests.filter((r) => r.operation === "file_change_diff").length,
    0,
  );
  fixture.fileChanges.set(sessionId, [
    changes("old", "old.rs"),
    changes("current", "src/你好.rs"),
  ]);
  fixture.fileDiffs.set(`${sessionId}:current:src/你好.rs`, {
    patch: "--- src/你好.rs\n+++ src/你好.rs\n@@ -1 +1 @@\n-before\n+after\n",
    truncated: false,
    interrupted: true,
  });
  await page.evaluate(
    (sessionId) =>
      window.__emit("sidecar://data-changed", {
        entityKind: "file_changes",
        sessionId,
        runId: "current",
      }),
    sessionId,
  );
  await waitFor(async () => (await cards.count()) === 2);
  const panel = page.getByRole("region", {
    name: "Recorded file changes panel",
    exact: true,
  });
  const viewport = page.locator(".timeline-viewport");
  assert.equal(
    await viewport.getByLabel("Recorded file changes", { exact: true }).count(),
    0,
  );
  const panelBefore = await panel.boundingBox();
  fixture.previews.set(sessionId, {
    sessionId,
    parts: [
      {
        kind: "text",
        text: "Fresh streamed reply\n\n" + "More response text.\n\n".repeat(80),
      },
    ],
    cursor: "file-changes-stream",
  });
  await page.evaluate(
    (sessionId) =>
      window.__emit("sidecar://data-changed", {
        sessionId,
        entityKind: "stream_chunk",
      }),
    sessionId,
  );
  await page.getByText("Fresh streamed reply", { exact: true }).waitFor();
  const assertDocked = async () => {
    const dock = await panel.boundingBox();
    const messages = await viewport.boundingBox();
    const composer = await page
      .getByRole("textbox", { name: "Message", exact: true })
      .boundingBox();
    assert.ok(
      Math.abs(dock.y - panelBefore.y) <= 1,
      "streaming must not move the file panel",
    );
    assert.ok(
      messages.y + messages.height <= dock.y + 1,
      "file panel must follow the scroll viewport",
    );
    assert.ok(
      dock.y + dock.height <= composer.y,
      "file panel must stay above the composer",
    );
  };
  await assertDocked();
  await viewport.evaluate((node) => {
    node.scrollTop = 0;
  });
  await assertDocked();
  await cards.last().locator("summary").click();
  await page
    .getByRole("button", {
      name: "View recorded diff: src/你好.rs",
      exact: true,
    })
    .click();
  const dialog = page.getByRole("dialog", {
    name: "File changes",
    exact: true,
  });
  await dialog.getByText("-before", { exact: true }).waitFor();
  assert.match(await dialog.textContent(), /External changes interrupted/);
  assert.equal(
    fixture.requests.filter((r) => r.operation === "file_change_diff").length,
    1,
  );
  fixture.timelines
    .get(sessionId)
    .push(row(13, "current", "A later tool result"));
  await page.evaluate(
    (sessionId) =>
      window.__emit("sidecar://data-changed", {
        entityKind: "timeline",
        sessionId,
      }),
    sessionId,
  );
  await page.getByText("A later tool result", { exact: true }).waitFor();
  assert.equal(await dialog.count(), 1); // New messages must not replace the pinned panel or dialog.
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "detached" });
  assert.notEqual(await cards.last().getAttribute("open"), null);
  fixture.fileChanges.set(sessionId, [changes("old", "old.rs")]);
  await page.evaluate(() => window.__reconnect());
  await waitFor(async () => (await cards.count()) === 1);
  assert.deepEqual(errors, []);
});
test("agent provenance and the task tree refresh through lightweight invalidations", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  const root = fixture.sessions[0].id;
  const child = "child-agent";
  fixture.timelines.set(root, [
    {
      id: 11,
      sessionId: root,
      partIndex: 0,
      ts: new Date().toISOString(),
      kind: "message",
      role: "user",
      content: "The user task",
      status: "completed",
      metadata: {},
    },
    {
      id: 12,
      sessionId: root,
      partIndex: 0,
      ts: new Date().toISOString(),
      kind: "message",
      role: "user",
      content: "Peer finding",
      status: "completed",
      metadata: {
        input_origin: { kind: "agent", sender_agent: child },
        input_effect: "cooperate",
      },
    },
  ]);
  fixture.timelines.set(child, [
    {
      id: 21,
      sessionId: child,
      partIndex: 0,
      ts: new Date().toISOString(),
      kind: "message",
      role: "assistant",
      content: "Complete child evidence",
      status: "completed",
      metadata: {},
    },
  ]);
  const directory = {
    scope_id: "scope-1",
    self_id: root,
    revision: 1,
    next_cursor: null,
    agents: [
      {
        id: root,
        parent_id: null,
        title: "Main",
        task: {
          origin: "user",
          message_id: "task",
          summary: "The user task",
          truncated: false,
        },
        lifecycle: "open",
        activity: "calling_model",
        current_run_id: "scope-1",
        can_send: false,
        can_wait: false,
        can_close: false,
      },
      {
        id: child,
        parent_id: root,
        title: "Research",
        task: {
          origin: "delegation",
          message_id: "assignment",
          summary: "Investigate evidence",
          truncated: false,
        },
        lifecycle: "open",
        activity: "idle",
        current_run_id: "child-run",
        can_send: true,
        can_wait: true,
        can_close: true,
      },
    ],
  };
  fixture.agentDirectories.set(root, directory);
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  const peer = page.locator("article").filter({ hasText: "Peer finding" });
  await peer.waitFor();
  assert.match(await peer.getAttribute("class"), /neutral/);
  await peer.getByText(`Agent message · ${child}`, { exact: true }).waitFor();
  assert.equal(
    await peer
      .getByRole("button", { name: "Reset conversation from this message" })
      .count(),
    0,
  );
  await page
    .locator(".timeline-user-bubble")
    .getByText("The user task", { exact: true })
    .waitFor();
  const tree = page.getByLabel("Agent task tree");
  await tree.locator("summary").click();
  await tree.getByText("idle", { exact: true }).waitFor();
  directory.agents[1].activity = "closed";
  directory.agents[1].lifecycle = "closed";
  directory.revision++;
  await page.evaluate(() =>
    window.__emit("sidecar://data-changed", {
      entityKind: "agent_directory",
      entityId: "scope-1",
    }),
  );
  await tree.getByText("closed", { exact: true }).waitFor();
  await tree.getByRole("button", { name: /Research/ }).click();
  await tree.getByText("Complete child evidence", { exact: true }).waitFor();
  assert.deepEqual(errors, []);
});
async function openFixture(t, viewport = { width: 480, height: 900 }) {
  const page = await browser.newPage({ viewport });
  page.setDefaultTimeout(8000);
  t.after(() => page.close());
  const fixture = createFixture(),
    errors = await installFixture(page, fixture);
  await page.goto(url);
  await page.getByText("Demo project", { exact: true }).waitFor();
  return { page, fixture, errors };
}
async function waitFor(predicate) {
  for (let i = 0; i < 100; i++) {
    if (await predicate()) return;
    await delay(50);
  }
  assert.fail("Timed out waiting for expected state");
}

async function openDesktopFixture(t, label, initialMode = "main") {
  const page = await browser.newPage({
    viewport:
      label === "bubble"
        ? { width: 72, height: 72 }
        : { width: 480, height: 900 },
  });
  t.after(() => page.close());
  const fixture = createFixture();
  const errors = await installFixture(page, fixture);
  await page.addInitScript(
    ({ label, url, initialMode }) => {
      window.isTauri = true;
      window.__nativeCalls = [];
      window.__failBubble = false;
      window.__windowMode = initialMode;
      window.__clientSize = { width: 480, height: 900 };
      const callbacks = new Map();
      const listeners = new Map();
      let nextCallback = 1;
      window.__emitNativeEvent = (event, payload) => {
        for (const [id, listener] of listeners) {
          if (listener.event === event)
            callbacks.get(listener.handler)?.({ event, id, payload });
        }
      };
      window.__TAURI_INTERNALS__ = {
        metadata: { currentWindow: { label }, currentWebview: { label } },
        transformCallback: (callback) => {
          const id = nextCallback++;
          callbacks.set(id, callback);
          return id;
        },
        unregisterCallback: (id) => callbacks.delete(id),
        invoke: async (operation, parameters) => {
          window.__nativeCalls.push({ operation, parameters });
          switch (operation) {
            case "server_connection_info":
              return { localUrl: url, addresses: [url], port: 1476 };
            case "load_sidecar_window_state":
            case "restore_main_window_state":
              return { mode: window.__windowMode };
            case "enter_bubble_mode":
              if (window.__failBubble)
                throw new Error(
                  "Bubble did not finish rendering; the main window has been kept visible.",
                );
              window.__windowMode = "bubble";
              return { mode: "bubble", bubblePosition: { x: 24, y: 24 } };
            case "plugin:event|listen": {
              const id = nextCallback++;
              listeners.set(id, parameters);
              return id;
            }
            case "plugin:event|unlisten":
              listeners.delete(parameters.eventId);
              return null;
            case "plugin:window|inner_size":
              return window.__clientSize;
            case "plugin:window|outer_size":
              return {
                width: window.__clientSize.width + 16,
                height: window.__clientSize.height + 8,
              };
            case "plugin:window|outer_position":
              return { x: -900, y: 80 };
            case "plugin:window|is_maximized":
              return false;
            default:
              return null;
          }
        },
      };
      window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
        unregisterListener: () => {},
      };
    },
    { label, url, initialMode },
  );
  await page.goto(url);
  return { page, errors };
}

test("desktop bubble renders, acknowledges readiness and restores through the native host", async (t) => {
  const { page, errors } = await openDesktopFixture(t, "bubble");
  const restore = page.getByRole("button", {
    name: "Restore Dolores",
    exact: true,
  });
  await restore.waitFor();
  assert.equal(await page.locator("[data-bubble]").count(), 1);
  const bounds = await restore.boundingBox();
  assert.equal(bounds.width, 68);
  assert.equal(bounds.height, 68);
  await page.evaluate(() =>
    window.dispatchEvent(
      new CustomEvent("dolores:bubble-window-health-probe", {
        detail: "ready-check",
      }),
    ),
  );
  await waitFor(() =>
    page.evaluate(() =>
      window.__nativeCalls.some(
        (call) =>
          call.operation === "ack_bubble_window_health" &&
          call.parameters.nonce === "ready-check" &&
          call.parameters.healthy === true,
      ),
    ),
  );
  await restore.click();
  await waitFor(() =>
    page.evaluate(() =>
      window.__nativeCalls.some(
        (call) => call.operation === "show_main_window_recovering",
      ),
    ),
  );
  assert.deepEqual(errors, []);
});

test("desktop bubble transitions use the host for clicks, startup restoration and rendering failure", async (t) => {
  const { page, errors } = await openDesktopFixture(t, "main");
  await page.getByText("Demo project", { exact: true }).waitFor();
  await page
    .getByRole("button", { name: "Collapse to bubble", exact: true })
    .click();
  await waitFor(() =>
    page.evaluate(() =>
      window.__nativeCalls.some(
        (call) =>
          call.operation === "enter_bubble_mode" &&
          call.parameters.anchor !== null,
      ),
    ),
  );
  assert.equal(
    await page.evaluate(() =>
      window.__nativeCalls.some(
        (call) => call.operation === "plugin:window|hide",
      ),
    ),
    false,
  );
  const restored = await openDesktopFixture(t, "main", "bubble");
  await waitFor(() =>
    restored.page.evaluate(() =>
      window.__nativeCalls.some(
        (call) =>
          call.operation === "enter_bubble_mode" &&
          call.parameters.anchor === null,
      ),
    ),
  );
  await page.evaluate(() => {
    window.__failBubble = true;
  });
  await page
    .getByRole("button", { name: "Collapse to bubble", exact: true })
    .click();
  await waitFor(() =>
    page.evaluate(
      () =>
        window.__nativeCalls.filter(
          (call) => call.operation === "enter_bubble_mode",
        ).length >= 2,
    ),
  );
  assert.equal(
    await page.evaluate(() =>
      window.__nativeCalls.some(
        (call) => call.operation === "plugin:window|hide",
      ),
    ),
    false,
  );
  assert.deepEqual(errors, []);
  assert.deepEqual(restored.errors, []);
});

test("desktop startup restores through the host and resize persistence saves the client area", async (t) => {
  const { page, errors } = await openDesktopFixture(t, "main");
  await page.getByText("Demo project", { exact: true }).waitFor();
  await waitFor(() =>
    page.evaluate(() =>
      window.__nativeCalls.some(
        (call) => call.operation === "restore_main_window_state",
      ),
    ),
  );
  assert.equal(
    await page.evaluate(() =>
      window.__nativeCalls.some(
        (call) => call.operation === "plugin:window|set_size",
      ),
    ),
    false,
  );
  // Startup temporarily suppresses geometry saves. Move/resize after it settles.
  await delay(400);
  for (const size of [
    { width: 600, height: 900 },
    { width: 720, height: 1080 },
  ]) {
    await page.evaluate((size) => {
      window.__nativeCalls = [];
      window.__clientSize = size;
      window.__emitNativeEvent("tauri://resize", size);
    }, size);
    await waitFor(() =>
      page.evaluate(() =>
        window.__nativeCalls.some(
          (call) => call.operation === "save_sidecar_window_state",
        ),
      ),
    );
    const saved = await page.evaluate(
      () =>
        window.__nativeCalls.find(
          (call) => call.operation === "save_sidecar_window_state",
        ).parameters.request.state,
    );
    assert.deepEqual(saved.main, {
      x: -900,
      y: 80,
      ...size,
      sizeKind: "inner",
    });
    assert.equal(saved.mainMaximized, false);
    assert.equal(
      await page.evaluate(() =>
        window.__nativeCalls.some(
          (call) => call.operation === "plugin:window|outer_size",
        ),
      ),
      false,
    );
  }
  assert.deepEqual(errors, []);
});
test("project expansion, chat rendering, math, fenced code and theme switching", async (t) => {
  const { page, errors } = await openFixture(t);
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  await page.locator(".markdown-code-block").waitFor();
  assert.equal(await page.locator(".katex").count(), 1);
  assert.equal(
    await page.locator(".markdown-code-block code").textContent(),
    "const answer = 42;\n",
  );
  await page.getByRole("button", { name: "Choose theme", exact: true }).click();
  await page.getByRole("menuitemradio", { name: "Light", exact: true }).click();
  assert.equal(
    await page.locator("main.sidecar-shell").getAttribute("data-theme"),
    "light",
  );
  assert.equal(await page.evaluate(() => window.__connections()), 1);
  assert.deepEqual(errors, []);
});
test("created sessions refresh expanded projects after an event while the chat is open", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  await page.getByText("Demo project", { exact: true }).click();
  await page
    .getByRole("button", { name: "Select project", exact: true })
    .click();
  await page
    .getByRole("dialog")
    .getByText("Demo project", { exact: true })
    .click();
  await page
    .locator(".sidecar-composer [role=textbox]")
    .fill("Create a new task");
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await page.getByText("New browser task", { exact: true }).waitFor();
  const before = fixture.requests.filter(
    (r) =>
      r.operation === "list_sessions" &&
      r.args.request?.projectId === fixture.project.id,
  ).length;
  await page.evaluate(() =>
    window.__emit("sidecar://data-changed", {
      entityKind: "session_list",
      entityId: "",
    }),
  );
  await waitFor(
    () =>
      fixture.requests.filter(
        (r) =>
          r.operation === "list_sessions" &&
          r.args.request?.projectId === fixture.project.id,
      ).length > before,
  );
  await page.getByRole("button", { name: "Home", exact: true }).click();
  await page.getByText("New browser task", { exact: true }).first().waitFor();
  assert.equal(
    await page
      .getByRole("tab", { name: "Projects", exact: true })
      .getAttribute("aria-selected"),
    "true",
  );
  await page.getByRole("tab", { name: "Sessions", exact: true }).click();
  await page.getByText("New browser task", { exact: true }).first().waitFor();
  assert.deepEqual(errors, []);
});
test("settings tabs and desktop preference autosave remain usable at a mobile width", async (t) => {
  const { page, fixture, errors } = await openFixture(t, {
    width: 390,
    height: 844,
  });
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.locator(".settings-page").waitFor();
  await page.getByRole("tab", { name: "Desktop", exact: true }).click();
  const input = page.getByLabel("Global stop hotkey", { exact: true });
  await input.fill("Ctrl+Shift+Escape");
  await waitFor(() =>
    fixture.requests.some((r) => r.operation === "save_desktop_settings"),
  );
  assert.equal(fixture.settings.globalStopHotkey, "Ctrl+Shift+Escape");
  await page.getByRole("tab", { name: "Models", exact: true }).click();
  await page.getByText("Local provider", { exact: true }).first().waitFor();
  await page.getByRole("tab", { name: "MCP", exact: true }).click();
  await page.getByRole("button", { name: "More", exact: true }).click();
  await page
    .getByRole("menuitemradio", {
      name: "Environments & installers",
      exact: true,
    })
    .click();
  await page
    .getByRole("button", { name: "Add existing environment", exact: true })
    .waitFor();
  await page.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitemradio", { name: "Rules", exact: true }).click();
  await page
    .getByRole("heading", { name: "Agent rules", exact: true })
    .waitFor();
  assert.deepEqual(errors, []);
});
test("reconnecting a browser refreshes authoritative session data", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  await page.getByText("Demo project", { exact: true }).click();
  fixture.sessions = [
    { ...fixture.sessions[0], id: "remote-session", title: "Created from PC" },
    ...fixture.sessions,
  ];
  await page.evaluate(() => window.__reconnect());
  await page.getByText("Created from PC", { exact: true }).first().waitFor();
  assert.deepEqual(errors, []);
});

test("legacy SSE can be imported, tested, saved and reopened without changing transport", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("tab", { name: "MCP", exact: true }).click();
  await page.getByRole("button", { name: "Add server", exact: true }).click();
  const dialog = page.getByRole("dialog", {
    name: "Add MCP server",
    exact: true,
  });
  await dialog
    .getByRole("button", { name: "Import MCP JSON", exact: true })
    .click();
  await dialog
    .getByPlaceholder("Paste a JSON object containing an mcpServers map")
    .fill(
      JSON.stringify({
        mcpServers: {
          "Legacy tools": {
            type: "sse",
            url: "https://example.com/sse",
            headers: { "X-Api-Key": "test-key" },
            auth: "test-token",
          },
        },
      }),
    );
  await dialog
    .getByRole("button", { name: "Import configuration", exact: true })
    .click();
  assert.equal(await dialog.getByRole("combobox").inputValue(), "sse");
  assert.equal(
    await dialog.getByLabel("URL", { exact: true }).inputValue(),
    "https://example.com/sse",
  );
  await dialog
    .getByRole("button", { name: "Test connection", exact: true })
    .click();
  await dialog.getByRole("button", { name: "Add server", exact: true }).click();
  await page.getByText("Legacy tools", { exact: true }).waitFor();
  const saved = fixture.requests.find(
    (request) => request.operation === "save_mcp_server",
  ).args.request;
  assert.equal(saved.transport, "sse");
  assert.equal(saved.auth, "test-token");
  assert.deepEqual(JSON.parse(saved.headersJson), { "X-Api-Key": "test-key" });
  await page
    .getByRole("button", {
      name: "View MCP server details for Legacy tools",
      exact: true,
    })
    .click();
  const details = page.getByRole("dialog", {
    name: "MCP server details for Legacy tools",
    exact: true,
  });
  await details.getByText("Configured", { exact: true }).waitFor();
  await page.keyboard.press("Escape");
  await page
    .getByRole("button", { name: "Edit MCP server", exact: true })
    .click();
  const editor = page.getByRole("dialog", {
    name: "Edit MCP server",
    exact: true,
  });
  assert.equal(await editor.getByRole("combobox").inputValue(), "sse");
  assert.equal(
    await editor.getByLabel("URL", { exact: true }).inputValue(),
    saved.url,
  );
  assert.equal(
    await editor
      .getByLabel("Keep stored bearer token", { exact: true })
      .isChecked(),
    true,
  );
  assert.deepEqual(errors, []);
});

test("Managed resources require explicit defaults and jobs survive closing the manager", async (t) => {
  const { page, fixture, errors } = await openFixture(t, {
    width: 390,
    height: 844,
  });
  page.on("dialog", (dialog) => dialog.accept());
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("tab", { name: "MCP", exact: true }).click();
  await page
    .getByRole("button", { name: "Environments and installers", exact: true })
    .click();
  let dialog = page.getByRole("dialog", {
    name: "Environments and installers",
    exact: true,
  });
  await dialog.getByText("node: Bundled runtime", { exact: true }).waitFor();
  await dialog
    .getByRole("button", { name: "Add existing environment", exact: true })
    .click();
  await dialog
    .getByLabel("Environment name", { exact: true })
    .fill("Local Node");
  await dialog
    .getByLabel("Existing environment directory on the host", { exact: true })
    .fill("/opt/node/bin");
  await dialog
    .getByRole("button", { name: "Add environment", exact: true })
    .click();
  let card = dialog.getByRole("article", { name: "Local Node", exact: true });
  await card.waitFor();
  assert.deepEqual(fixture.installations.defaults, {});
  await card.getByRole("button", { name: "Set default", exact: true }).click();
  await card.getByRole("button", { name: "Default", exact: true }).waitFor();
  await card.getByRole("button", { name: "Rename", exact: true }).click();
  await card.getByLabel("Resource name", { exact: true }).fill("Work Node");
  await card.getByRole("button", { name: "Save", exact: true }).click();
  card = dialog.getByRole("article", { name: "Work Node", exact: true });
  await card.waitFor();
  await card.getByRole("button", { name: "Remove", exact: true }).click();
  await card.waitFor({ state: "detached" });
  assert.deepEqual(fixture.installations.defaults, {});
  await dialog.getByRole("button", { name: "installers", exact: true }).click();
  await dialog.getByRole("button", { name: "Install", exact: true }).click();
  await dialog
    .getByLabel("Environment name", { exact: true })
    .fill("Managed Node");
  await dialog
    .getByLabel("Installation directory on the host", { exact: true })
    .fill("${exe_dir}/node-managed");
  await dialog
    .getByRole("button", { name: "Review installation", exact: true })
    .click();
  await dialog
    .getByText("environment:node:${exe_dir}/node-managed", { exact: true })
    .waitFor();
  assert.equal(
    fixture.requests.filter(
      (request) => request.operation === "start_installation",
    ).length,
    0,
  );
  await dialog
    .getByRole("button", { name: "Start installation", exact: true })
    .click();
  await dialog
    .getByText("Starting custom installer", { exact: true })
    .waitFor();
  await dialog.getByRole("button", { name: "Close", exact: true }).click();
  await page
    .getByRole("button", { name: "Environments and installers", exact: true })
    .click();
  dialog = page.getByRole("dialog", {
    name: "Environments and installers",
    exact: true,
  });
  await dialog.getByRole("button", { name: "jobs", exact: true }).click();
  await dialog.getByRole("button", { name: "View log", exact: true }).click();
  await dialog
    .getByText("Starting custom installer", { exact: true })
    .waitFor();
  await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
  await dialog
    .getByRole("button", { name: "Verify existing installation", exact: true })
    .click();
  await dialog.getByText("Installed and verified", { exact: true }).waitFor();
  assert.equal(
    fixture.requests.filter(
      (request) => request.operation === "start_installation",
    ).length,
    1,
  );
  assert.deepEqual(errors, []);
});

test("Resource lists refresh after broadcast notifications and reconnection", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("tab", { name: "MCP", exact: true }).click();
  await page
    .getByRole("button", { name: "Environments and installers", exact: true })
    .click();
  const dialog = page.getByRole("dialog", {
    name: "Environments and installers",
    exact: true,
  });
  await dialog.getByText("node: Bundled runtime", { exact: true }).waitFor();
  const before = fixture.requests.filter(
    (request) => request.operation === "installation_overview",
  ).length;
  fixture.installations.resources.push({
    id: "remote-node",
    name: "Added from PC",
    kind: "environment",
    runtime: "node",
    root: "${exe_dir}/node",
    version: "v99.0.0",
    commands: { node: "bin/node" },
    env: {},
    key: "node:remote",
    createdAt: 0,
  });
  await page.evaluate(() =>
    window.__emit("sidecar://data-changed", {
      entityKind: "installation",
      entityId: "remote-node",
    }),
  );
  const card = dialog.getByRole("article", {
    name: "Added from PC",
    exact: true,
  });
  await card.waitFor();
  assert.ok(
    fixture.requests.filter(
      (request) => request.operation === "installation_overview",
    ).length > before,
  );
  fixture.installations.defaults.node = "remote-node";
  await page.evaluate(() => window.__reconnect());
  await card.getByRole("button", { name: "Default", exact: true }).waitFor();
  assert.deepEqual(errors, []);
});

test("Installer imports upload prepared packages and can be removed independently of resources", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  page.on("dialog", (dialog) => dialog.accept());
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("tab", { name: "MCP", exact: true }).click();
  await page
    .getByRole("button", { name: "Environments and installers", exact: true })
    .click();
  const dialog = page.getByRole("dialog", {
    name: "Environments and installers",
    exact: true,
  });
  await dialog.getByRole("button", { name: "installers", exact: true }).click();
  await dialog.locator('input[type="file"]').setInputFiles({
    name: "custom.zip",
    mimeType: "application/zip",
    buffer: Buffer.from("prepared installer package"),
  });
  await dialog.getByText("Imported installer", { exact: false }).waitFor();
  const upload = fixture.requests.find(
    (request) => request.operation === "import_installer",
  );
  assert.equal(upload.args.request.filename, "custom.zip");
  assert.equal(
    Buffer.from(upload.args.request.data, "base64").toString(),
    "prepared installer package",
  );
  await dialog
    .getByRole("button", { name: "Remove installer", exact: true })
    .click();
  await dialog
    .getByText("Imported installer", { exact: false })
    .waitFor({ state: "detached" });
  assert.equal(fixture.installations.packages.length, 1);
  assert.equal(fixture.installations.packages[0].builtin, true);
  assert.deepEqual(errors, []);
});

test("virtual chat renders a bounded window and follows streaming only while pinned", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  const sessionId = fixture.sessions[0].id;
  fixture.timelines.set(
    sessionId,
    Array.from({ length: 200 }, (_, index) => ({
      id: index + 1,
      sessionId,
      partIndex: index + 1,
      ts: "",
      kind: index % 2 ? "assistant" : "user",
      role: index % 2 ? "assistant" : "user",
      content: `Message ${index + 1}\n\n${"Variable height content. ".repeat((index % 5) + 1)}`,
      status: "completed",
    })),
  );
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  await page.getByText("Message 200", { exact: true }).waitFor();
  assert.ok(
    (await page.locator(".timeline-virtual-chat article").count()) < 100,
  );
  const viewport = page.locator('.timeline-virtual-chat [role="region"]');
  const emit = () =>
    page.evaluate(
      (sessionId) =>
        window.__emit("sidecar://data-changed", {
          sessionId,
          entityKind: "stream_chunk",
          entityId: "",
        }),
      sessionId,
    );
  fixture.previews.set(sessionId, {
    sessionId,
    parts: [{ kind: "text", text: "Streaming first chunk" }],
    cursor: "cursor-1",
  });
  await emit();
  await page.getByText("Streaming first chunk", { exact: true }).waitFor();
  await waitFor(() =>
    viewport.evaluate(
      (node) => node.scrollHeight - node.clientHeight - node.scrollTop < 90,
    ),
  );
  // Real wheel input cancels the virtual list's smooth follow animation.
  await viewport.hover();
  await page.mouse.wheel(0, -1800);
  await page
    .getByRole("button", { name: "Enable auto-follow", exact: true })
    .waitFor();
  const position = await viewport.evaluate((node) => node.scrollTop);
  fixture.previews.set(sessionId, {
    sessionId,
    parts: [{ kind: "text", text: " and second chunk" }],
    cursor: "cursor-2",
  });
  await emit();
  await waitFor(() =>
    fixture.requests.some(
      (r) =>
        r.operation === "load_session_stream_preview" &&
        r.args.cursor === "cursor-1",
    ),
  );
  await delay(200);
  assert.ok(
    Math.abs((await viewport.evaluate((node) => node.scrollTop)) - position) <
      40,
  );
  await page
    .getByRole("button", { name: "Enable auto-follow", exact: true })
    .click();
  await page
    .getByText("Streaming first chunk and second chunk", { exact: true })
    .waitFor();
  await waitFor(() =>
    viewport.evaluate(
      (node) => node.scrollHeight - node.clientHeight - node.scrollTop < 90,
    ),
  );
  assert.deepEqual(errors, []);
});
test("provider dialog saves and closes through the native Svelte form", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("tab", { name: "Models", exact: true }).click();
  await page.getByRole("button", { name: "Add provider", exact: true }).click();
  const dialog = page.getByRole("dialog");
  await dialog
    .getByLabel("Provider name", { exact: true })
    .fill("New provider");
  await dialog
    .getByLabel("Base URL", { exact: true })
    .fill("https://example.test/v1");
  await dialog.getByLabel("API key", { exact: true }).fill("test-key");
  await dialog
    .getByRole("button", { name: "Add provider", exact: true })
    .click();
  await waitFor(() =>
    page
      .getByRole("dialog")
      .count()
      .then((count) => count === 0),
  );
  await page.getByText("New provider", { exact: true }).first().waitFor();
  assert.equal(
    fixture.settings.providers.at(-1).baseUrl,
    "https://example.test/v1",
  );
  assert.deepEqual(errors, []);
});

test("task list hover is limited to the Step button and its popover", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  const sessionId = fixture.sessions[0].id;
  fixture.agentPlans.set(sessionId, {
    session_id: sessionId,
    run_id: "plan-run",
    version: 1,
    updated_at: "2026-10-12T08:00:00Z",
    items: [
      { step: "Inspect project", status: "in_progress" },
      { step: "Implement and verify", status: "pending" },
    ],
  });
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  const button = page.getByRole("button", {
    name: "Step 1 of 2, Running",
    exact: true,
  });
  const popover = page.getByRole("region", { name: "Task list", exact: true });
  await button.waitFor();
  const bounds = await button.boundingBox();
  const centerY = bounds.y + bounds.height / 2;
  for (const x of [bounds.x - 20, bounds.x + bounds.width + 20, 12, 468]) {
    await page.mouse.move(x, centerY);
    assert.equal(
      await button.getAttribute("aria-expanded"),
      "false",
      "empty space beside Step must not open the task list",
    );
    assert.equal(await popover.count(), 0);
  }
  await button.hover();
  await popover.waitFor();
  assert.equal(await button.getAttribute("aria-expanded"), "true");
  await page.mouse.move(bounds.x + bounds.width + 20, centerY);
  await waitFor(async () => (await popover.count()) === 0);
  await button.hover();
  await popover.waitFor();
  await popover.getByText("Implement and verify", { exact: true }).hover();
  assert.equal(
    await popover.count(),
    1,
    "moving into the task list must keep it open",
  );
  await page.mouse.move(12, centerY);
  await waitFor(async () => (await popover.count()) === 0);
  await button.click();
  await page.mouse.move(12, centerY);
  assert.equal(await popover.count(), 1, "clicking Step pins the task list");
  await page.mouse.click(12, centerY);
  await waitFor(async () => (await popover.count()) === 0);
  // Keyboard focus still reveals the plan, and leaving the button closes it.
  await button.focus();
  await page.keyboard.press("Tab");
  await page.keyboard.press("Shift+Tab");
  assert.equal(
    await button.evaluate((node) => node === document.activeElement),
    true,
  );
  await popover.waitFor();
  await page.keyboard.press("Tab");
  await waitFor(async () => (await popover.count()) === 0);
  assert.deepEqual(errors, []);
});

test("tool details stay inside the viewport after virtual chat scrolling", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  const sessionId = fixture.sessions[0].id;
  const rows = Array.from({ length: 200 }, (_, index) => ({
    id: index + 1,
    sessionId,
    partIndex: index + 1,
    ts: "",
    kind: "user",
    role: "user",
    content: `Before tool ${index + 1}`,
    status: "completed",
  }));
  rows.push({
    id: 201,
    sessionId,
    partIndex: 201,
    ts: "",
    kind: "tool",
    content: "execute_script",
    status: "completed",
    toolCallDbId: 42,
    toolCallId: "tool-42",
  });
  fixture.timelines.set(sessionId, rows);
  fixture.toolCalls.set(42, {
    id: 42,
    sessionId,
    runId: "run-1",
    itemId: 201,
    toolCallId: "tool-42",
    toolName: "execute_script",
    args: { script: "pwd" },
    metadata: {},
    resultText: "tool-result-visible",
    status: "completed",
    startedAt: "2026-10-12T01:00:00Z",
  });
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  const trigger = page.locator(".tool-inspector-button");
  await trigger.waitFor({ state: "attached" });
  const viewport = page.locator('.timeline-virtual-chat [role="region"]');
  await waitFor(() => viewport.evaluate((node) => node.scrollTop > 1000));
  let resultText = "tool-result-visible";
  for (const theme of ["Light", "Dark"]) {
    await page
      .getByRole("button", { name: "Choose theme", exact: true })
      .click();
    await page.getByRole("menuitemradio", { name: theme, exact: true }).click();
    await page.locator(".timeline-foldout-summary").hover();
    await trigger.click();
    const dialog = page.getByRole("dialog", {
      name: "Tool details",
      exact: true,
    });
    await dialog.getByText(resultText, { exact: true }).waitFor();
    const bounds = await dialog.locator(".tool-inspector-dialog").boundingBox();
    assert.ok(
      bounds.y >= 0 && bounds.y + bounds.height <= 900,
      "tool panel must fit viewport",
    );
    assert.ok(bounds.x >= 0 && bounds.x + bounds.width <= 480);
    assert.equal(
      await dialog.evaluate((node) =>
        node.parentElement.classList.contains("sidecar-shell"),
      ),
      true,
    );
    const result = dialog.getByText(resultText, { exact: true });
    await result.scrollIntoViewIfNeeded();
    const point = await result.boundingBox();
    assert.equal(
      await result.evaluate(
        (node, point) =>
          node.contains(
            document.elementFromPoint(
              point.x + point.width / 2,
              point.y + point.height / 2,
            ),
          ),
        point,
      ),
      true,
    );
    resultText = `${theme} refreshed result`;
    fixture.toolCalls.get(42).resultText = resultText;
    await dialog.getByRole("button", { name: "Refresh", exact: true }).click();
    await dialog.getByText(resultText, { exact: true }).waitFor();
    await page.keyboard.press("Shift+Tab");
    assert.equal(
      await dialog.evaluate((node) => node.contains(document.activeElement)),
      true,
    );
    await page.keyboard.press("Escape");
    assert.equal(await dialog.count(), 0);
  }
  assert.deepEqual(errors, []);
});

test("Markdown copies the selection from its context menu and the full reply from its footer", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  const sessionId = fixture.sessions[0].id;
  const content =
    "# Heading\n\n**选中这部分** and unselected text.\n\n```ts\nconst answer = 42;\n```";
  const history = Array.from({ length: 200 }, (_, index) => ({
    id: index + 1,
    sessionId,
    partIndex: index + 1,
    ts: "",
    kind: "user",
    role: "user",
    content: `History ${index + 1}`,
    status: "completed",
  }));
  fixture.timelines.set(sessionId, [
    ...history,
    {
      id: 201,
      sessionId,
      partIndex: 201,
      ts: "",
      kind: "assistant",
      role: "assistant",
      content,
      status: "completed",
    },
  ]);
  await page.evaluate(() => {
    window.__copiedMessages = [];
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: async (text) => window.__copiedMessages.push(text) },
    });
  });
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  const markdown = page.locator(
    ".timeline-message-assistant .markdown-content",
  );
  const text = markdown.locator("strong");
  await text.waitFor();
  const viewport = page.locator('.timeline-virtual-chat [role="region"]');
  await waitFor(() => viewport.evaluate((node) => node.scrollTop > 1000));
  const selectText = () =>
    text.evaluate((node) => {
      const range = document.createRange();
      const textNode = document
        .createTreeWalker(node, NodeFilter.SHOW_TEXT)
        .nextNode();
      range.setStart(textNode, 1);
      range.setEnd(textNode, 4);
      const selection = window.getSelection();
      selection.removeAllRanges();
      selection.addRange(range);
      const rect = range.getBoundingClientRect();
      return { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 };
    });
  const menu = page.getByRole("menu", {
    name: "Selected text actions",
    exact: true,
  });
  for (const theme of ["Light", "Dark"]) {
    await page
      .getByRole("button", { name: "Choose theme", exact: true })
      .click();
    await page.getByRole("menuitemradio", { name: theme, exact: true }).click();
    const point = await selectText();
    await page.mouse.click(point.x, point.y, { button: "right" });
    await menu.waitFor();
    assert.equal(
      await menu.evaluate((node) =>
        node.parentElement.classList.contains("sidecar-shell"),
      ),
      true,
    );
    const bounds = await menu.boundingBox();
    assert.ok(bounds.x >= 0 && bounds.x + bounds.width <= 480);
    assert.ok(bounds.y >= 0 && bounds.y + bounds.height <= 900);
    // Copy uses the selection captured on right-click, even after focus changes.
    await page.evaluate(() => window.getSelection().removeAllRanges());
    await menu.getByRole("menuitem", { name: "Copy", exact: true }).click();
    assert.equal(await menu.count(), 0);
    assert.equal(
      await page.evaluate(() => window.__copiedMessages.at(-1)),
      "中这部",
    );
    await text.click({ button: "right" });
    assert.equal(await menu.count(), 0);
    assert.equal(
      await page.getByText("Copy content", { exact: true }).count(),
      0,
    );
    const footer = page.locator(".timeline-assistant-actions");
    const footerBounds = await footer.boundingBox();
    const markdownBounds = await markdown.boundingBox();
    assert.ok(footerBounds.y >= markdownBounds.y + markdownBounds.height);
    await footer.getByRole("button", { name: "Copy", exact: true }).click();
    await footer.getByRole("button", { name: "Copied", exact: true }).waitFor();
    assert.equal(
      await page.evaluate(() => window.__copiedMessages.at(-1)),
      content,
    );
    const reopen = await selectText();
    await page.mouse.click(reopen.x, reopen.y, { button: "right" });
    await menu.waitFor();
    await page.keyboard.press("Escape");
    assert.equal(await menu.count(), 0);
  }
  const user = page.locator(".timeline-user-bubble-group").last();
  await user.hover();
  await user.getByRole("button", { name: "Copy", exact: true }).click();
  assert.equal(
    await page.evaluate(() => window.__copiedMessages.at(-1)),
    "History 200",
  );
  assert.deepEqual(errors, []);
});

test("prepending older history preserves the reading anchor", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  const sessionId = fixture.sessions[0].id;
  const items = Array.from({ length: 200 }, (_, index) => ({
    id: index + 1,
    sessionId,
    partIndex: index + 1,
    ts: "",
    kind: "user",
    role: "user",
    content: `History ${index + 1}`,
    status: "completed",
  }));
  fixture.timelines.set(sessionId, items.slice(100));
  fixture.olderCursors.set(sessionId, "101");
  fixture.olderPages.set("101", {
    items: items.slice(0, 100),
    olderCursor: null,
  });
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  await page.getByText("History 200", { exact: true }).waitFor();
  const viewport = page.locator('.timeline-virtual-chat [role="region"]');
  await delay(150);
  assert.equal(
    fixture.requests.filter(
      (r) => r.operation === "load_session_timeline_before",
    ).length,
    0,
  );
  await viewport.evaluate((node) => {
    node.scrollTop = 200;
  });
  await waitFor(() =>
    fixture.requests.some(
      (r) => r.operation === "load_session_timeline_before",
    ),
  );
  await waitFor(() => viewport.evaluate((node) => node.scrollTop > 1000));
  await page.getByText("History 103", { exact: true }).waitFor();
  await viewport.evaluate((node) => {
    node.scrollTop = 0;
  });
  await page.getByText("History 1", { exact: true }).waitFor();
  assert.deepEqual(errors, []);
});
test("streaming math updates safely and persisted messages replace the preview", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  const sessionId = fixture.sessions[0].id;
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  await page.locator(".katex").waitFor();
  const emit = (kind, entityId = "") =>
    page.evaluate(
      ({ sessionId, kind, entityId }) =>
        window.__emit("sidecar://data-changed", {
          sessionId,
          entityKind: kind,
          entityId,
        }),
      { sessionId, kind, entityId },
    );
  fixture.previews.set(sessionId, {
    sessionId,
    parts: [{ kind: "text", text: "Streaming formula\n\n$$\nx^2" }],
    cursor: "math-1",
  });
  await emit("stream_chunk");
  await page.getByText("Streaming formula", { exact: true }).waitFor();
  assert.equal(await page.locator(".katex").count(), 1);
  fixture.previews.set(sessionId, {
    sessionId,
    parts: [{ kind: "text", text: "\n$$\n\nFormula complete" }],
    cursor: "math-2",
  });
  await emit("stream_chunk");
  await page.getByText("Formula complete", { exact: true }).waitFor();
  assert.equal(await page.locator(".katex").count(), 2);
  fixture.timelines.get(sessionId).push({
    id: 3,
    sessionId,
    partIndex: 3,
    ts: "",
    kind: "assistant",
    role: "assistant",
    content: "Persisted formula $x^2$",
    status: "completed",
  });
  fixture.previews.set(sessionId, {
    sessionId,
    parts: [],
    cursor: null,
    reset: true,
  });
  await emit("stream_chunk");
  await emit("timeline", "3");
  await page.getByText("Persisted formula", { exact: false }).waitFor();
  await waitFor(() =>
    page
      .getByText("Formula complete", { exact: true })
      .count()
      .then((count) => count === 0),
  );
  assert.deepEqual(errors, []);
});

test("session invalidation replaces a sealed preview even when a legacy zero message event is coalesced", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  const sessionId = fixture.sessions[0].id;
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  await page.locator(".katex").waitFor();
  const answer = "The completed answer must remain visible";
  fixture.previews.set(sessionId, {
    sessionId,
    parts: [{ kind: "text", text: answer }],
    cursor: "work-final:1",
    reset: true,
  });
  await page.evaluate(
    (sessionId) =>
      window.__emit("sidecar://data-changed", {
        sessionId,
        entityKind: "stream_chunk",
      }),
    sessionId,
  );
  await page.getByText(answer, { exact: true }).waitFor();

  fixture.timelines.get(sessionId).push({
    id: 3,
    sessionId,
    partIndex: 0,
    ts: "",
    kind: "assistant",
    role: "assistant",
    content: answer,
    status: "completed",
  });
  fixture.previews.set(sessionId, {
    sessionId,
    parts: [],
    cursor: null,
    reset: true,
  });
  await page.evaluate((sessionId) => {
    for (const [entityKind, entityId] of [
      ["stream_chunk", null],
      ["timeline", null],
      ["timeline", "0"],
      ["session", sessionId],
    ])
      window.__emit("sidecar://data-changed", {
        sessionId,
        entityKind,
        entityId,
      });
  }, sessionId);
  await page
    .locator(
      `[data-sidecar-message-key="conversation:${sessionId}:3:assistant:0"]`,
    )
    .waitFor({ timeout: 5000 });
  assert.equal(await page.getByText(answer, { exact: true }).count(), 1);
  assert.equal(
    fixture.requests.some(
      (request) =>
        request.operation === "load_session_timeline_entries" &&
        request.args.request.conversationIds.includes(0),
    ),
    false,
  );
  assert.deepEqual(errors, []);
});

test("a sealed preview remains visible until its canonical timeline reaches the settlement watermark", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  const sessionId = fixture.sessions[0].id;
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  await page.locator(".katex").waitFor();
  const emit = (entityKind, entityId = null) =>
    page.evaluate(
      (payload) => window.__emit("sidecar://data-changed", payload),
      { sessionId, entityKind, entityId },
    );
  fixture.previews.set(sessionId, {
    sessionId,
    parts: [{ kind: "text", text: "Visible during finalization" }],
    cursor: "settling:1",
    reset: true,
  });
  await emit("stream_chunk");
  await page
    .getByText("Visible during finalization", { exact: true })
    .waitFor();

  // Refreshing an older assistant message must not end a different Work's preview.
  const requestsBefore = fixture.requests.length;
  await emit("timeline", "2");
  await waitFor(() =>
    fixture.requests
      .slice(requestsBefore)
      .some((r) => r.operation === "load_session_timeline_entries"),
  );
  assert.equal(
    await page
      .getByText("Visible during finalization", { exact: true })
      .count(),
    1,
  );

  const source = { generation: "store-a", commitSeq: 260 };
  fixture.timelines.get(sessionId).push({
    id: 3,
    sessionId,
    partIndex: 0,
    ts: "",
    kind: "assistant",
    role: "assistant",
    content: "Canonical final reply",
    status: "completed",
  });
  fixture.previews.set(sessionId, {
    sessionId,
    parts: [],
    cursor: null,
    reset: true,
    source,
  });
  let release;
  const gate = new Promise((resolve) => {
    release = resolve;
  });
  t.after(() => release());
  let askedMinimum;
  await page.route("**/api/load_session_timeline", async (route) => {
    askedMinimum = route.request().postDataJSON().minimum;
    await gate;
    await route.fallback();
  });
  await emit("stream_chunk");
  await waitFor(() => askedMinimum !== undefined);
  assert.deepEqual(askedMinimum, source);
  assert.equal(
    await page
      .getByText("Visible during finalization", { exact: true })
      .count(),
    1,
  );
  assert.equal(
    await page.getByText("Canonical final reply", { exact: true }).count(),
    0,
  );
  release();
  await page.getByText("Canonical final reply", { exact: true }).waitFor();
  await waitFor(
    async () =>
      (await page
        .getByText("Visible during finalization", { exact: true })
        .count()) === 0,
  );
  assert.deepEqual(errors, []);
});
test("server address popover supports copy and Escape", async (t) => {
  const { page, errors } = await openFixture(t);
  await page.evaluate(() => {
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: {
        writeText: async (text) => {
          window.__copiedAddress = text;
        },
      },
    });
  });
  await page
    .getByRole("button", { name: "Server address", exact: true })
    .click();
  await page
    .getByRole("dialog", { name: "Server address", exact: true })
    .waitFor();
  await page
    .getByRole("button", { name: "Copy server address", exact: true })
    .click();
  assert.equal(await page.evaluate(() => window.__copiedAddress), url);
  await page
    .getByRole("button", { name: "Copied address", exact: true })
    .waitFor();
  await page.keyboard.press("Escape");
  assert.equal(
    await page
      .getByRole("dialog", { name: "Server address", exact: true })
      .count(),
    0,
  );
  assert.deepEqual(errors, []);
});

test("durable incomplete runs expose Continue after reopening without an in-memory failure", async (t) => {
  for (const resolution of [
    { kind: "limited", detail: "provider_budget" },
    { kind: "interrupted", detail: "process_lost" },
    {
      kind: "failed",
      detail: {
        kind: "empty_reply",
        message: "The model ended without a visible reply",
      },
    },
    {
      kind: "failed",
      detail: { kind: "cleanup_failed", message: "Run cleanup failed" },
    },
  ]) {
    const { page, fixture, errors } = await openFixture(t);
    const sessionId = fixture.sessions[0].id;
    fixture.runs.set(sessionId, { runId: "fixture-run", resolution });
    fixture.timelines.set(sessionId, [
      {
        id: 1,
        sessionId,
        partIndex: 0,
        ts: "",
        kind: "user",
        role: "user",
        content: "Answer the question",
        status: "completed",
      },
      {
        id: 2,
        sessionId,
        partIndex: 0,
        ts: "",
        kind: "assistant",
        role: "assistant",
        content: "",
        reasoning: "Thinking before interruption",
        status: "ready",
        metadata: { is_end: true },
      },
    ]);
    await page.getByText("Demo project", { exact: true }).click();
    await page.getByText("Existing task", { exact: true }).first().click();
    const resume = page.getByRole("button", {
      name: "Continue conversation",
      exact: true,
    });
    await resume.waitFor();
    if (resolution.kind === "failed")
      await page
        .getByText(resolution.detail.message, { exact: false })
        .waitFor();
    fixture.runs.set(sessionId, {
      runId: "fixture-run",
      resolution: { kind: "completed" },
    });
    await page.evaluate(
      (sessionId) =>
        window.__emit("sidecar://data-changed", {
          sessionId,
          entityKind: "timeline",
          entityId: null,
        }),
      sessionId,
    );
    await waitFor(async () => (await resume.count()) === 0);
    assert.deepEqual(errors, []);
    await page.close();
  }
});

test("runtime panel follows invalidations and reconnects without accepting older revisions", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  fixture.toolRuntimeState = {
    scopeId: "session-1",
    viewRevision: 1,
    tools: [],
    runtime: {
      runtime_id: "runtime-1",
      revision: 1,
      phase: "open",
      active: [],
      resources: [],
      shutdown: null,
    },
  };
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  await page
    .getByRole("button", { name: "Session actions", exact: true })
    .click();
  await page
    .getByRole("menuitem", { name: "Session management", exact: true })
    .click();
  await page.getByText("Tool runtime", { exact: false }).waitFor();
  await waitFor(() =>
    fixture.requests.some(
      (request) => request.operation === "get_tool_runtime_state",
    ),
  );
  const panel = page
    .locator("section")
    .filter({ has: page.getByText("Visible capabilities", { exact: true }) })
    .last();
  fixture.toolRuntimeState.runtime = {
    ...fixture.toolRuntimeState.runtime,
    revision: 3,
    phase: "quarantined",
    shutdown: { complete: false, errors: ["pending cleanup"], active_work: 1 },
  };
  await page.evaluate(() =>
    window.__emit("sidecar://data-changed", {
      entityKind: "tool_runtime",
      entityId: "runtime-1:3",
      sessionId: "session-1",
    }),
  );
  await panel
    .getByText("Shutdown incomplete: pending cleanup", { exact: true })
    .waitFor();
  const before = fixture.requests.filter(
    (request) => request.operation === "get_tool_runtime_state",
  ).length;
  fixture.toolRuntimeState.runtime = {
    ...fixture.toolRuntimeState.runtime,
    revision: 2,
    phase: "open",
    shutdown: null,
  };
  await page.evaluate(() => window.__reconnect());
  await waitFor(
    () =>
      fixture.requests.filter(
        (request) => request.operation === "get_tool_runtime_state",
      ).length > before,
  );
  await delay(50);
  assert.equal(
    await panel
      .getByText("Shutdown incomplete: pending cleanup", { exact: true })
      .count(),
    1,
  );
  assert.deepEqual(errors, []);
});

test("late tool outcomes refresh the conversation after a lightweight invalidation", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  const row = {
    id: 3,
    sessionId: "session-1",
    partIndex: 3,
    ts: "",
    kind: "tool",
    content: "execute_script",
    status: "error",
    toolCallDbId: 3,
    toolCallId: "late-call",
  };
  fixture.timelines.get("session-1").push(row);
  fixture.toolCalls.set(3, {
    id: 3,
    sessionId: "session-1",
    runId: "run-1",
    itemId: 3,
    toolCallId: "late-call",
    toolName: "execute_script",
    args: {},
    metadata: {},
    resultText: "outcome unknown",
    status: "error",
    startedAt: "2026-10-21T01:00:00Z",
  });
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  await page.locator(".timeline-foldout-error").waitFor();
  row.status = "completed";
  Object.assign(fixture.toolCalls.get(3), {
    status: "completed",
    resultText: "actual final result",
  });
  await page.evaluate(() =>
    window.__emit("sidecar://data-changed", {
      entityKind: "tool_invocation",
      sessionId: "session-1",
      entityId: "fixed-invocation",
    }),
  );
  await waitFor(
    async () => (await page.locator(".timeline-foldout-error").count()) === 0,
  );
  await page.locator(".timeline-foldout-summary").hover();
  await page.locator(".tool-inspector-button").click();
  await page
    .getByRole("dialog", { name: "Tool details", exact: true })
    .getByText("actual final result", { exact: true })
    .waitFor();
  assert.deepEqual(errors, []);
});

test("native search citations appear as safe deduplicated source links", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  fixture.timelines.get("session-1")[1].metadata = {
    citations: [
      { url: "https://www.rust-lang.org/", title: "Rust source" },
      { url: "https://www.rust-lang.org/", title: "Duplicate" },
      { url: "javascript:alert(1)", title: "Unsafe source" },
    ],
  };
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  const source = page.getByRole("link", { name: "Rust source", exact: true });
  await source.waitFor();
  assert.equal(await source.getAttribute("href"), "https://www.rust-lang.org/");
  assert.equal(
    await page.getByRole("link", { name: "Duplicate", exact: true }).count(),
    0,
  );
  assert.equal(
    await page
      .getByRole("link", { name: "Unsafe source", exact: true })
      .count(),
    0,
  );
  assert.deepEqual(errors, []);
});

test("Python environments switch defaults independently of other runtimes", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("tab", { name: "MCP", exact: true }).click();
  await page
    .getByRole("button", { name: "Environments and installers", exact: true })
    .click();
  const dialog = page.getByRole("dialog", {
    name: "Environments and installers",
    exact: true,
  });
  for (const name of ["Data Python", "Work Python"]) {
    await dialog
      .getByRole("button", { name: "Add existing environment", exact: true })
      .click();
    await dialog.getByLabel("Runtime", { exact: true }).selectOption("python");
    assert.equal(
      await dialog
        .getByLabel("Runtime", { exact: true })
        .locator('option[value="powershell"]')
        .count(),
      1,
    );
    assert.equal(
      await dialog
        .getByLabel("Runtime", { exact: true })
        .locator('option[value="lua"]')
        .count(),
      1,
    );
    await dialog.getByLabel("Environment name", { exact: true }).fill(name);
    await dialog
      .getByLabel("Existing environment directory on the host", { exact: true })
      .fill(`/opt/${name}`);
    await dialog
      .getByRole("button", { name: "Add environment", exact: true })
      .click();
    const card = dialog.getByRole("article", { name, exact: true });
    await card.waitFor();
    await card
      .getByRole("button", { name: "Set default", exact: true })
      .click();
    await card.getByRole("button", { name: "Default", exact: true }).waitFor();
  }
  const selected = fixture.installations.resources.find(
    (item) => item.name === "Work Python",
  );
  assert.deepEqual(fixture.installations.defaults, { python: selected.id });
  await dialog
    .getByRole("article", { name: "Data Python", exact: true })
    .getByRole("button", { name: "Set default", exact: true })
    .waitFor();
  assert.deepEqual(errors, []);
});

test("custom installers accept multiline initial requirements and an empty list", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  fixture.installations.packages.push({
    digest: "uv-python",
    builtin: true,
    manifest: {
      protocol: 1,
      id: "example.python-dependencies",
      version: "1.0.0",
      name: "Python (uv)",
      description: "Install uv and an isolated Python environment",
      platforms: ["linux-x86_64"],
      inputs: {
        target: {
          label: "Python installation directory",
          kind: "directory",
          default: "${exe_dir}/bin/python",
          choices: [],
        },
        packages: {
          label: "Initial packages",
          kind: "string_list",
          default: '["numpy", "requests"]',
          choices: [],
        },
      },
      outputs: ["uv", "python"].map((runtime) => ({
        kind: "environment",
        runtime,
        root: `\${input.target}/${runtime}`,
        key: `environment:${runtime}:\${input.target}/${runtime}`,
        lifetime: "registered",
      })),
      scripts: { install: "install.sh", verify: "verify.sh" },
      resources: [],
      requires: [],
    },
  });
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("tab", { name: "MCP", exact: true }).click();
  await page
    .getByRole("button", { name: "Environments and installers", exact: true })
    .click();
  const dialog = page.getByRole("dialog", {
    name: "Environments and installers",
    exact: true,
  });
  await dialog.getByRole("button", { name: "installers", exact: true }).click();
  for (const requirements of ["numpy>=2\nrequests[security]", ""]) {
    await dialog
      .getByRole("button", { name: "Install", exact: true })
      .nth(1)
      .click();
    assert.equal(
      await dialog.getByLabel("Initial packages", { exact: true }).inputValue(),
      "numpy\nrequests",
    );
    await dialog
      .getByLabel("Initial packages", { exact: true })
      .fill(requirements);
    await dialog
      .getByRole("button", { name: "Review installation", exact: true })
      .click();
    await dialog
      .getByRole("button", { name: "Start installation", exact: true })
      .waitFor();
    const request = fixture.requests
      .filter((request) => request.operation === "plan_installation")
      .at(-1);
    assert.deepEqual(
      JSON.parse(request.args.request.inputs.packages),
      requirements ? ["numpy>=2", "requests[security]"] : [],
    );
    assert.equal(fixture.installPlan.outputs.length, 2);
    assert.equal(
      fixture.requests.filter(
        (request) => request.operation === "start_installation",
      ).length,
      0,
    );
    await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
  }
  assert.deepEqual(errors, []);
});

test("one composer button switches between send, steering and stop without changing the run", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  assert.equal(
    await page.getByRole("button", { name: "Send", exact: true }).count(),
    1,
  );
  assert.equal(
    await page
      .getByRole("button", { name: "Stop response", exact: true })
      .count(),
    0,
  );
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  const sessionId = fixture.sessions[0].id;
  fixture.eventState = { sessionId, runId: "active-run", state: "running" };
  await page.evaluate(
    (payload) => window.__emit("sidecar://agent-run-state", payload),
    fixture.eventState,
  );
  await page
    .getByRole("button", { name: "Stop response", exact: true })
    .waitFor();
  const send = page.getByRole("button", { name: "Send", exact: true });
  const stop = page.getByRole("button", { name: "Stop response", exact: true });
  assert.equal(await send.count(), 0);
  const textarea = page.locator(".sidecar-composer [role=textbox]");
  await textarea.fill("   ");
  assert.equal(
    await stop.count(),
    1,
    "whitespace alone is not sendable content",
  );
  await textarea.press("Enter");
  assert.equal(
    fixture.requests.filter((r) => r.operation === "interrupt_session").length,
    0,
    "Enter in an empty composer must not stop a task",
  );
  await textarea.fill("Change the current task direction");
  await send.waitFor();
  assert.equal(await stop.count(), 0);
  await textarea.press("ControlOrMeta+a");
  await page.keyboard.press("Backspace");
  await stop.waitFor();
  await textarea.fill("Change the current task direction");
  await send.click();
  await waitFor(() =>
    fixture.requests.some((r) => r.operation === "send_user_input"),
  );
  const request = fixture.requests.find(
    (r) => r.operation === "send_user_input",
  ).args.request;
  assert.equal(request.target.runId, "active-run");
  assert.equal(request.target.sessionId, sessionId);
  assert.match(request.commandKey, /^[0-9a-f-]{36}$/);
  await page
    .getByText("Queued for the current task", { exact: true })
    .waitFor();
  await page
    .getByRole("button", { name: "Stop response", exact: true })
    .click();
  await waitFor(() =>
    fixture.requests.some((r) => r.operation === "interrupt_session"),
  );
  assert.deepEqual(
    fixture.requests.find((r) => r.operation === "interrupt_session").args
      .request,
    { sessionId, runId: "active-run" },
  );
  assert.deepEqual(errors, []);
});

test("run closing retains draft and stopping blocks further sends", async (t) => {
  const { page, fixture } = await openFixture(t);
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  const sessionId = fixture.sessions[0].id;
  fixture.eventState = { sessionId, runId: "closing-run", state: "running" };
  await page.evaluate(
    (payload) => window.__emit("sidecar://agent-run-state", payload),
    fixture.eventState,
  );
  await page
    .getByRole("button", { name: "Stop response", exact: true })
    .waitFor();
  fixture.sendInputError = "run_closing: task already finalizing; retain draft";
  const textarea = page.locator(".sidecar-composer [role=textbox]");
  await textarea.fill("Keep this correction");
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await waitFor(async () => !(await textarea.evaluate((el) => el.readOnly)));
  assert.equal(await textarea.textContent(), "Keep this correction");
  fixture.eventState = { sessionId, runId: "closing-run", state: "stopping" };
  await page.evaluate(
    (payload) => window.__emit("sidecar://agent-run-state", payload),
    fixture.eventState,
  );
  await waitFor(
    async () =>
      !(await page
        .getByRole("button", { name: "Send", exact: true })
        .isEnabled()),
  );
  assert.equal(await textarea.textContent(), "Keep this correction");
});

test("a retry after lost input response reuses the same command key", async (t) => {
  const { page, fixture } = await openFixture(t);
  const textarea = page.locator(".sidecar-composer [role=textbox]");
  fixture.sendInputError = "temporary network failure";
  await textarea.fill("A retryable submission");
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await waitFor(
    () =>
      fixture.requests.filter((r) => r.operation === "send_user_input")
        .length === 1,
  );
  await waitFor(
    async () =>
      await page.getByRole("button", { name: "Send", exact: true }).isEnabled(),
  );
  fixture.sendInputError = null;
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await page.getByText("New browser task", { exact: true }).waitFor();
  const requests = fixture.requests.filter(
    (r) => r.operation === "send_user_input",
  );
  assert.equal(requests.length, 2);
  assert.equal(
    requests[0].args.request.commandKey,
    requests[1].args.request.commandKey,
  );
});

test("an input receipt never clears a newer draft revision with identical text", async (t) => {
  const { page, errors } = await openFixture(t);
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  let release, entered;
  const pending = new Promise((resolve) => {
    release = resolve;
  });
  const received = new Promise((resolve) => {
    entered = resolve;
  });
  t.after(() => release());
  await page.route("**/api/send_user_input", async (route) => {
    entered();
    await pending;
    await route.fallback();
  });
  const editor = page.getByRole("textbox", { name: "Message", exact: true });
  await editor.fill("Same text");
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await received;
  await editor.fill("A newer draft");
  await editor.fill("Same text");
  release();
  await waitFor(
    async () =>
      await page.getByRole("button", { name: "Send", exact: true }).isEnabled(),
  );
  assert.equal(await editor.textContent(), "Same text");
  assert.deepEqual(errors, []);
});

test("session browser entry reuses its window and refreshes from root invalidations and reconnect", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  const button = page.locator(".session-browser-button");
  await page.waitForFunction(() => {
    const button = document.querySelector(".session-browser-button");
    return button && !button.disabled;
  });
  assert.equal(await button.getAttribute("data-browser-open"), "false");
  assert.match(await button.getAttribute("class"), /text-zinc-500/);
  await button.click();
  await page.waitForFunction(
    () =>
      document.querySelector(".session-browser-button")?.dataset.browserOpen ===
      "true",
  );
  assert.match(await button.getAttribute("class"), /text-blue-500/);
  await button.click();
  await waitFor(
    () =>
      fixture.requests.filter((r) => r.operation === "show_session_browser")
        .length === 2,
  );
  assert.equal(fixture.browsers.get(fixture.sessions[0].id).pageCount, 1);
  await page.waitForFunction(
    () => !document.querySelector(".session-browser-button")?.disabled,
  );
  const reads = () =>
    fixture.requests.filter((r) => r.operation === "get_session_browser")
      .length;
  const before = reads();
  await page.evaluate(() =>
    window.__emit("sidecar://data-changed", {
      entityKind: "browser",
      sessionId: "other-root",
    }),
  );
  await delay(100);
  assert.equal(
    reads(),
    before,
    "another root's change must not refresh this browser",
  );
  fixture.browsers.set(fixture.sessions[0].id, {
    rootSessionId: fixture.sessions[0].id,
    available: true,
    open: false,
    pageCount: 0,
  });
  await page.evaluate(
    (sessionId) =>
      window.__emit("sidecar://data-changed", {
        entityKind: "browser",
        sessionId,
      }),
    fixture.sessions[0].id,
  );
  await page.waitForFunction(
    () =>
      document.querySelector(".session-browser-button")?.dataset.browserOpen ===
      "false",
  );
  fixture.browsers.set(fixture.sessions[0].id, {
    rootSessionId: fixture.sessions[0].id,
    available: true,
    open: true,
    pageCount: 1,
  });
  await page.evaluate(() => window.__reconnect());
  await page.waitForFunction(
    () =>
      document.querySelector(".session-browser-button")?.dataset.browserOpen ===
      "true",
  );
  await page.screenshot({ path: "/tmp/dolores-session-browser-button.png" });
  assert.deepEqual(errors, []);
});

test("child session browser entry displays and opens its root browser", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  const child = {
    ...fixture.sessions[0],
    id: "child-session",
    title: "Child task",
    agentKind: "sub",
  };
  fixture.childSessions = [child];
  fixture.browserRoots = new Map([[child.id, fixture.sessions[0].id]]);
  fixture.browsers.set(fixture.sessions[0].id, {
    rootSessionId: fixture.sessions[0].id,
    available: true,
    open: true,
    pageCount: 2,
  });
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  await page
    .getByRole("button", { name: "Session actions", exact: true })
    .click();
  await page.getByRole("menuitem", { name: "Session management" }).click();
  await page.getByRole("tab", { name: "Child sessions", exact: true }).click();
  await page.getByText("Child task", { exact: true }).click();
  await waitFor(() =>
    fixture.requests.some(
      (r) =>
        r.operation === "get_session_browser" && r.args.sessionId === child.id,
    ),
  );
  const button = page.locator(".session-browser-button");
  await page.waitForFunction(
    () => !document.querySelector(".session-browser-button")?.disabled,
  );
  assert.equal(await button.getAttribute("data-browser-open"), "true");
  await button.click();
  await waitFor(() =>
    fixture.requests.some(
      (r) =>
        r.operation === "show_session_browser" && r.args.sessionId === child.id,
    ),
  );
  assert.equal(fixture.browsers.get(fixture.sessions[0].id).pageCount, 2);
  fixture.browsers.set(fixture.sessions[0].id, {
    rootSessionId: fixture.sessions[0].id,
    available: true,
    open: false,
    pageCount: 0,
  });
  await page.evaluate(
    (sessionId) =>
      window.__emit("sidecar://data-changed", {
        entityKind: "browser",
        sessionId,
      }),
    fixture.sessions[0].id,
  );
  await page.waitForFunction(
    () =>
      document.querySelector(".session-browser-button")?.dataset.browserOpen ===
      "false",
  );
  assert.deepEqual(errors, []);
});

test("browser context menu closes the shared browser and allows reopening without submitting a task", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  const button = page.locator(".session-browser-button");
  await page.waitForFunction(
    () => !document.querySelector(".session-browser-button")?.disabled,
  );
  await button.click();
  await page.waitForFunction(
    () =>
      document.querySelector(".session-browser-button")?.dataset.browserOpen ===
      "true",
  );
  await page.waitForFunction(
    () => !document.querySelector(".session-browser-button")?.disabled,
  );
  await button.click({ button: "right" });
  const menu = page.getByRole("menu", { name: "Session browser", exact: true });
  await menu.waitFor();
  await page.keyboard.press("Escape");
  await menu.waitFor({ state: "hidden" });
  await button.click({ button: "right" });
  await menu
    .getByRole("menuitem", { name: "Close browser", exact: true })
    .click();
  await page.waitForFunction(
    () =>
      document.querySelector(".session-browser-button")?.dataset.browserOpen ===
      "false",
  );
  assert.equal(
    fixture.requests.filter((r) => r.operation === "close_session_browser")
      .length,
    1,
  );
  assert.equal(
    fixture.requests.filter((r) => r.operation === "send_user_input").length,
    0,
  );
  await button.click({ button: "right" });
  assert.equal(
    await menu
      .getByRole("menuitem", { name: "Close browser", exact: true })
      .isDisabled(),
    true,
  );
  await page.keyboard.press("Escape");
  await button.click();
  await page.waitForFunction(
    () =>
      document.querySelector(".session-browser-button")?.dataset.browserOpen ===
      "true",
  );
  assert.deepEqual(errors, []);
});

test("attachment-only input uses send during a task and an empty finished task returns to send", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  fixture.eventState = {
    sessionId: fixture.sessions[0].id,
    runId: "attachment-run",
    state: "running",
  };
  await page.evaluate(
    (payload) => window.__emit("sidecar://agent-run-state", payload),
    fixture.eventState,
  );
  const stop = page.getByRole("button", { name: "Stop response", exact: true });
  const send = page.getByRole("button", { name: "Send", exact: true });
  await stop.waitFor();
  await page
    .locator(".sidecar-composer [role=textbox]")
    .evaluate((textarea) => {
      const bytes = Uint8Array.from(
        atob(
          "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+yht0AAAAASUVORK5CYII=",
        ),
        (byte) => byte.charCodeAt(0),
      );
      const transfer = new DataTransfer();
      transfer.items.add(new File([bytes], "pixel.png", { type: "image/png" }));
      textarea.dispatchEvent(
        new ClipboardEvent("paste", { bubbles: true, clipboardData: transfer }),
      );
    });
  await send.waitFor();
  assert.equal(await stop.count(), 0);
  const editor = page.locator(".sidecar-composer [role=textbox]");
  await editor.press("ControlOrMeta+a");
  await editor.press("Backspace");
  await stop.waitFor();
  fixture.eventState = { ...fixture.eventState, state: "completed" };
  await page.evaluate(
    (payload) => window.__emit("sidecar://agent-run-state", payload),
    fixture.eventState,
  );
  await send.waitFor();
  assert.equal(await stop.count(), 0);
  assert.equal(await send.isEnabled(), true);
  assert.deepEqual(errors, []);
});

test("interleaved reasoning, tools and text preserve order and independent row identities", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  const sessionId = fixture.sessions[0].id;
  const row = {
    id: 42,
    sessionId,
    ts: new Date().toISOString(),
    kind: "assistant",
    role: "assistant",
    status: "completed",
  };
  fixture.timelines.set(sessionId, [
    {
      ...row,
      partIndex: 0,
      reasoning: "Thinking before inspection",
      content: "Before inspection",
    },
    {
      ...row,
      partIndex: 1,
      kind: "tool",
      role: "tool",
      reasoning: null,
      content: "inspect",
      toolCallId: "call-inspect",
      toolCallDbId: 42,
    },
    {
      ...row,
      partIndex: 2,
      reasoning: "Thinking after inspection",
      content: "After inspection",
    },
    {
      ...row,
      partIndex: 4,
      reasoning: "Thinking before answer",
      content: "Final answer",
    },
  ]);
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  await page.getByText("Final answer", { exact: true }).waitFor();
  assert.equal(await page.locator(".thinking-block").count(), 3);
  for (const block of await page.locator(".thinking-block").all())
    await block.locator("summary").click();
  const text = await page.locator(".timeline-virtual-chat").innerText();
  const indices = [
    "Thinking before inspection",
    "Before inspection",
    "inspect",
    "Thinking after inspection",
    "After inspection",
    "Thinking before answer",
    "Final answer",
  ].map((value) => text.indexOf(value));
  assert.ok(indices.every((index) => index >= 0));
  // Match the standalone tool label, not the word inside a preceding sentence.
  assert.ok(
    text.indexOf("After inspection") > text.indexOf("Before inspection"),
    text,
  );
  fixture.previews.set(sessionId, {
    sessionId,
    parts: [
      { kind: "reasoning", text: "Streaming thought one" },
      { kind: "text", text: "Streaming progress one" },
      { kind: "reasoning", text: "Streaming thought two" },
      { kind: "text", text: "Streaming progress two" },
    ],
    cursor: "interleaved-1",
  });
  await page.evaluate(
    (sessionId) =>
      window.__emit("sidecar://data-changed", {
        sessionId,
        entityKind: "stream_chunk",
        entityId: "",
      }),
    sessionId,
  );
  await page.getByText("Streaming progress two", { exact: true }).waitFor();
  await page.getByText("Streaming thought two", { exact: true }).waitFor();
  assert.deepEqual(errors, []);
});

test("session files render as images in user messages, replies and tool details", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  const id = "a".repeat(64);
  const path = `/api/sessions/session-1/files/${id}`;
  const file = { fileId: id, url: path, mediaType: "image/png" };
  await page.route(`**${path}`, (route) =>
    route.fulfill({
      contentType: "image/png",
      body: Buffer.from(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a6XkAAAAASUVORK5CYII=",
        "base64",
      ),
    }),
  );
  const rows = fixture.timelines.get("session-1");
  rows[0].metadata = {
    input: [
      { type: "image", data: { type: "url", value: path }, media_type: "png" },
    ],
  };
  rows[1].metadata = { files: [file] };
  rows.push({
    id: 3,
    sessionId: "session-1",
    partIndex: 0,
    ts: "",
    kind: "tool",
    content: "browser",
    status: "completed",
    toolCallDbId: 3,
    toolCallId: "capture",
  });
  fixture.toolCalls.set(3, {
    id: 3,
    sessionId: "session-1",
    runId: "run-1",
    itemId: 3,
    toolCallId: "capture",
    toolName: "browser",
    args: {},
    metadata: { files: [file] },
    resultText: "Screenshot",
    status: "completed",
    startedAt: "2026-10-30T00:00:00Z",
  });
  await page.getByText("Demo project", { exact: true }).click();
  await page.getByText("Existing task", { exact: true }).first().click();
  await page
    .locator(".timeline-message-assistant .user-image-preview")
    .waitFor();
  assert.equal(await page.locator(".user-image-preview").count(), 2);
  await waitFor(() =>
    page
      .locator(".user-image-preview")
      .evaluateAll((images) =>
        images.every((image) => image.complete && image.naturalWidth > 0),
      ),
  );
  await page.locator(".timeline-message-assistant .user-image-button").click();
  await page.getByRole("dialog", { name: "Image", exact: true }).waitFor();
  await page.keyboard.press("Escape");
  await page.locator(".timeline-foldout-summary").hover();
  await page.locator(".tool-inspector-button").click();
  await page
    .getByRole("dialog", { name: "Tool details", exact: true })
    .locator(".user-image-preview")
    .waitFor();
  assert.deepEqual(errors, []);
});

test("inline resources keep their positions, undo bindings, and paste literal marker text", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  const editor = page.getByRole("textbox", { name: "Message", exact: true });
  await editor.fill("甲乙");
  await page.keyboard.press("ArrowLeft");
  await waitFor(() =>
    editor.evaluate(() => window.getSelection()?.anchorOffset === 1),
  );
  await editor.evaluate((el) => {
    const transfer = new DataTransfer();
    transfer.items.add(
      new File([" 原文\r\n🙂 [[ref:literal]]\n".repeat(1200)], "notes.txt", {
        type: "text/plain",
      }),
    );
    transfer.setData(
      "text/plain",
      " 原文\r\n🙂 [[ref:literal]]\n".repeat(1200),
    );
    el.dispatchEvent(
      new ClipboardEvent("paste", { bubbles: true, clipboardData: transfer }),
    );
  });
  const node = editor.locator(".inline-resource-text_attachment");
  await node.waitFor();
  assert.match(await editor.textContent(), /^甲Pasted text/);
  assert.match(await editor.textContent(), /乙$/);
  await node
    .getByRole("button", { name: "Preview Pasted text.txt", exact: true })
    .click();
  await waitFor(async () =>
    /\[\[ref:literal\]\]/.test(await node.locator("pre").textContent()),
  );
  await editor.press("ControlOrMeta+z");
  assert.equal(await node.count(), 0);
  await editor.press("ControlOrMeta+Shift+z");
  await node.waitFor();
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await page.getByText("New browser task", { exact: true }).waitFor();
  const request = fixture.requests.find(
    (r) => r.operation === "send_user_input",
  ).args.request;
  assert.match(request.document.body, /^甲\[\[ref:[A-Za-z0-9_-]+\]\]乙$/);
  assert.equal(
    Object.values(request.document.resources)[0].kind,
    "text_attachment",
  );
  assert.equal("attachments" in request, false);
  assert.equal(await page.locator(".input-document").count(), 1);
  assert.deepEqual(errors, []);
});

test("large text can be restored verbatim and IME confirmation never submits", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  const editor = page.getByRole("textbox", { name: "Message", exact: true });
  const text = "中文🙂 [[ref:literal]]\\path\n".repeat(1000);
  await editor.evaluate((el, text) => {
    const data = new DataTransfer();
    data.setData("text/plain", text);
    el.dispatchEvent(
      new ClipboardEvent("paste", { bubbles: true, clipboardData: data }),
    );
  }, text);
  await editor
    .getByRole("button", {
      name: "Restore Pasted text.txt as text",
      exact: true,
    })
    .click();
  await waitFor(
    async () => (await editor.locator(".inline-resource").count()) === 0,
  );
  assert.equal(
    await editor.evaluate((el) =>
      Array.from(el.children)
        .map((p) => p.textContent)
        .join("\n"),
    ),
    text,
  );
  await editor.evaluate((el) => {
    el.dispatchEvent(
      new CompositionEvent("compositionstart", { bubbles: true, data: "中" }),
    );
    el.dispatchEvent(
      new KeyboardEvent("keydown", {
        bubbles: true,
        key: "Enter",
        isComposing: true,
      }),
    );
    el.dispatchEvent(
      new CompositionEvent("compositionend", { bubbles: true, data: "中" }),
    );
    el.dispatchEvent(
      new KeyboardEvent("keydown", { bubbles: true, key: "Enter" }),
    );
  });
  assert.equal(
    fixture.requests.filter((r) => r.operation === "send_user_input").length,
    0,
  );
  assert.deepEqual(errors, []);
});

test("resource insertion cannot change environment and copied fragments receive new identities", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  const editor = page.getByRole("textbox", { name: "Message", exact: true });
  await editor.fill("A");
  await page.getByRole("button", { name: "Add", exact: true }).click();
  await page
    .locator(".composer-add-menu")
    .getByText("Sessions", { exact: true })
    .click();
  await page
    .getByRole("dialog")
    .getByText("Existing task", { exact: true })
    .click();
  await editor.locator(".inline-resource-conversation_reference").waitFor();
  assert.equal(
    await page
      .getByRole("button", { name: "Select project", exact: true })
      .count(),
    1,
  );
  const originalId = await editor
    .locator("[data-input-reference]")
    .getAttribute("data-input-reference");
  await editor.press("ControlOrMeta+a");
  const fragment = await editor.evaluate((el) => {
    const data = new DataTransfer();
    el.dispatchEvent(
      new ClipboardEvent("copy", { bubbles: true, clipboardData: data }),
    );
    return {
      structured: data.getData("application/x-dolores-document"),
      text: data.getData("text/plain"),
    };
  });
  assert.equal(fragment.text, "A[Existing task]");
  assert.ok(fragment.structured);
  await editor.press("End");
  await editor.evaluate((el, fragment) => {
    const data = new DataTransfer();
    data.setData("application/x-dolores-document", fragment.structured);
    el.dispatchEvent(
      new ClipboardEvent("paste", { bubbles: true, clipboardData: data }),
    );
  }, fragment);
  await waitFor(
    async () => (await editor.locator("[data-input-reference]").count()) === 2,
  );
  const ids = await editor
    .locator("[data-input-reference]")
    .evaluateAll((nodes) => nodes.map((n) => n.dataset.inputReference));
  assert.equal(ids[0], originalId);
  assert.notEqual(ids[1], originalId);
  assert.deepEqual(errors, []);
});

test("file drops use inline anchors and uploads block premature sends", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  let release;
  const ready = new Promise((resolve) => {
    release = resolve;
  });
  t.after(() => release());
  await page.route("**/api/input_resources?*", async (route) => {
    await ready;
    await route.fallback();
  });
  const editor = page.getByRole("textbox", { name: "Message", exact: true });
  await editor.fill("AB");
  await page.keyboard.press("ArrowLeft");
  await waitFor(() =>
    editor.evaluate(() => window.getSelection()?.anchorOffset === 1),
  );
  await editor.evaluate((el) => {
    const bytes = Uint8Array.from(
      atob(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a6XkAAAAASUVORK5CYII=",
      ),
      (byte) => byte.charCodeAt(0),
    );
    const data = new DataTransfer();
    data.items.add(new File([bytes], "pixel.png", { type: "image/png" }));
    data.items.add(
      new File(["file bytes"], "notes.txt", { type: "text/plain" }),
    );
    const selection = window.getSelection();
    const bounds = selection.getRangeAt(0).getBoundingClientRect();
    el.dispatchEvent(
      new DragEvent("drop", {
        bubbles: true,
        cancelable: true,
        dataTransfer: data,
        clientX: bounds.left,
        clientY: bounds.top + bounds.height / 2,
      }),
    );
  });
  await page.getByText("Preparing resources…", { exact: true }).waitFor();
  assert.equal(
    await page.getByRole("button", { name: "Send", exact: true }).isDisabled(),
    true,
  );
  await page.keyboard.press("Enter");
  assert.equal(
    fixture.requests.filter((r) => r.operation === "send_user_input").length,
    0,
  );
  await page.keyboard.insertText("Z");
  release();
  await editor.locator(".inline-resource-image_attachment").waitFor();
  await editor.locator(".inline-resource-file_reference").waitFor();
  assert.equal(await editor.textContent(), "AZpixel.pngnotes.txtB");
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await page.getByText("New browser task", { exact: true }).waitFor();
  const request = fixture.requests.find(
    (r) => r.operation === "send_user_input",
  ).args.request;
  assert.match(
    request.document.body,
    /^AZ\[\[ref:[A-Za-z0-9_-]+\]\]\[\[ref:[A-Za-z0-9_-]+\]\]B$/,
  );
  assert.deepEqual(
    Object.values(request.document.resources).map((r) => r.kind),
    ["image_attachment", "file_reference"],
  );
  assert.deepEqual(errors, []);
});
