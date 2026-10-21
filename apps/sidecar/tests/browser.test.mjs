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
async function openFixture(t, viewport = { width: 480, height: 900 }) {
  const page = await browser.newPage({ viewport });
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
  await page.locator(".sidecar-composer textarea").fill("Create a new task");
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
  await page.getByRole("tab", { name: "Rules", exact: true }).click();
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

test("Node.js environments require an explicit default and support adding, editing, installing and removing", async (t) => {
  const { page, fixture, errors } = await openFixture(t, {
    width: 390,
    height: 844,
  });
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("tab", { name: "MCP", exact: true }).click();
  await page
    .getByRole("button", { name: "Manage Node.js environments", exact: true })
    .click();
  await page
    .getByText("No Node.js environments added.", { exact: true })
    .waitFor();
  assert.equal(fixture.nodeEnvironments.defaultId, null);
  await page
    .getByRole("button", { name: "Add environment", exact: true })
    .click();
  await page.getByLabel("Environment name", { exact: true }).fill("Local Node");
  await page
    .getByLabel("Environment directory", { exact: true })
    .fill("/opt/node/bin");
  await page
    .getByRole("button", { name: "Add environment", exact: true })
    .click();
  await page
    .getByRole("article", { name: "Local Node", exact: true })
    .waitFor();
  assert.equal(fixture.nodeEnvironments.defaultId, null);
  await page
    .getByRole("button", { name: "Set Local Node as default", exact: true })
    .click();
  await page
    .getByRole("article", { name: "Local Node" })
    .getByText("Default", { exact: true })
    .waitFor();
  assert.equal(fixture.nodeEnvironments.defaultId, "node-1");
  await page
    .getByRole("button", { name: "Edit Local Node", exact: true })
    .click();
  await page.getByLabel("Environment name", { exact: true }).fill("Work Node");
  await page
    .getByRole("button", { name: "Save environment", exact: true })
    .click();
  await page.getByRole("article", { name: "Work Node", exact: true }).waitFor();
  await page
    .getByRole("button", { name: "Add environment", exact: true })
    .click();
  await page
    .getByRole("button", { name: "Install new environment", exact: true })
    .click();
  await page
    .getByLabel("Environment name", { exact: true })
    .fill("Managed Node");
  await page
    .getByLabel("Installation directory", { exact: true })
    .fill("${exe_dir}/node-managed");
  await page
    .getByRole("button", { name: "Install environment", exact: true })
    .click();
  await page
    .getByRole("article", { name: "Managed Node", exact: true })
    .waitFor();
  assert.equal(fixture.nodeEnvironments.defaultId, "node-1");
  const install = fixture.requests.find(
    (request) => request.operation === "install_node_environment",
  );
  assert.equal(install.args.request.targetDirectory, "${exe_dir}/node-managed");
  assert.equal(install.args.request.name, "Managed Node");
  await page
    .getByRole("button", { name: "Remove Work Node", exact: true })
    .click();
  await page
    .getByRole("article", { name: "Work Node", exact: true })
    .waitFor({ state: "detached" });
  assert.equal(fixture.nodeEnvironments.defaultId, null);
  await page
    .getByRole("button", { name: "Set Managed Node as default", exact: true })
    .waitFor();
  assert.deepEqual(errors, []);
});

test("Node.js environment lists refresh after broadcast notifications and reconnection", async (t) => {
  const { page, fixture, errors } = await openFixture(t);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("tab", { name: "MCP", exact: true }).click();
  await page
    .getByRole("button", { name: "Manage Node.js environments", exact: true })
    .click();
  await page
    .getByText("No Node.js environments added.", { exact: true })
    .waitFor();
  const before = fixture.requests.filter(
    (request) => request.operation === "list_node_environments",
  ).length;
  fixture.nodeEnvironments.items.push({
    id: "remote-node",
    name: "Added from PC",
    path: "${exe_dir}/node/bin",
    resolvedPath: "/app/node/bin",
    source: "existing",
    version: "v99.0.0",
    npxVersion: "99.0.0",
    available: true,
    error: null,
  });
  await page.evaluate(() =>
    window.__emit("sidecar://data-changed", {
      entityKind: "node_environments",
    }),
  );
  await page
    .getByRole("article", { name: "Added from PC", exact: true })
    .waitFor();
  assert.ok(
    fixture.requests.filter(
      (request) => request.operation === "list_node_environments",
    ).length > before,
  );
  fixture.nodeEnvironments.defaultId = "remote-node";
  await page.evaluate(() => window.__reconnect());
  await page
    .getByRole("article", { name: "Added from PC" })
    .getByText("Default", { exact: true })
    .waitFor();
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
      itemSeq: index + 1,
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
    text: "Streaming first chunk",
    reasoning: "",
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
    text: " and second chunk",
    reasoning: "",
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
  await page.locator(".sidecar-composer textarea").focus();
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
    itemSeq: index + 1,
    ts: "",
    kind: "user",
    role: "user",
    content: `Before tool ${index + 1}`,
    status: "completed",
  }));
  rows.push({
    id: 201,
    sessionId,
    itemSeq: 201,
    ts: "",
    kind: "tool",
    content: "shell_command",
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
    toolName: "shell_command",
    args: { command: "pwd" },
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
    itemSeq: index + 1,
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
      itemSeq: 201,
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
    itemSeq: index + 1,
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
    text: "Streaming formula\n\n$$\nx^2",
    reasoning: "",
    cursor: "math-1",
  });
  await emit("stream_chunk");
  await page.getByText("Streaming formula", { exact: true }).waitFor();
  assert.equal(await page.locator(".katex").count(), 1);
  fixture.previews.set(sessionId, {
    sessionId,
    text: "\n$$\n\nFormula complete",
    reasoning: "",
    cursor: "math-2",
  });
  await emit("stream_chunk");
  await page.getByText("Formula complete", { exact: true }).waitFor();
  assert.equal(await page.locator(".katex").count(), 2);
  fixture.timelines.get(sessionId).push({
    id: 3,
    sessionId,
    itemSeq: 3,
    ts: "",
    kind: "assistant",
    role: "assistant",
    content: "Persisted formula $x^2$",
    status: "completed",
  });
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
    itemSeq: 3,
    ts: "",
    kind: "tool",
    content: "shell_command",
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
    toolName: "shell_command",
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
