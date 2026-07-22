import test from "node:test";
import assert from "node:assert/strict";

import {
  applyMcpState,
  applySessionStart,
  bindStartupSession,
  createStartupProgress,
  finishStartupForRun,
  finishStartupRequest,
  finishStartupForSession,
} from "./startupProgress.ts";

test("a session-start notification opens cold-start progress", () => {
  const started = applySessionStart(null, 1, { sessionId: "session-a" });

  assert.deepEqual(started, {
    requestId: 1,
    sessionId: "session-a",
    phase: "creating",
    error: null,
  });
});

test("a matching session-start notification preserves existing progress", () => {
  const current = createStartupProgress(1, "session-a");
  const started = applySessionStart(current, 2, { sessionId: "session-a" });

  assert.equal(started, current);
});

test("the first MCP event binds a newly-created session", () => {
  const created = createStartupProgress(1, null);
  const connecting = applyMcpState(created, {
    sessionId: "session-a",
    state: "connecting",
  });

  assert.deepEqual(connecting, {
    requestId: 1,
    sessionId: "session-a",
    phase: "connecting",
    error: null,
  });
});

test("MCP events from another session are ignored", () => {
  const current = createStartupProgress(1, "session-a");
  const updated = applyMcpState(current, {
    sessionId: "session-b",
    state: "connected",
  });

  assert.equal(updated, current);
});

test("an MCP error is retained while the agent continues starting", () => {
  const current = createStartupProgress(1, "session-a");
  const updated = applyMcpState(current, {
    sessionId: "session-a",
    state: "error",
    error: "server unavailable",
  });

  assert.equal(updated?.phase, "error");
  assert.equal(updated?.error, "server unavailable");
});

test("tool discovery keeps the server name for startup progress", () => {
  const current = createStartupProgress(1, "session-a");
  const updated = applyMcpState(current, {
    sessionId: "session-a",
    serverName: "filesystem",
    state: "fetching_tools",
  });

  assert.equal(updated?.phase, "fetching_tools");
  assert.equal(updated?.serverName, "filesystem");
});

test("only the matching run or request can finish startup", () => {
  const current = bindStartupSession(
    createStartupProgress(2, null),
    2,
    "session-a",
  );

  assert.equal(finishStartupForRun(current, "session-b"), current);
  assert.equal(finishStartupRequest(current, 1), current);
  assert.equal(finishStartupForRun(current, "session-a"), null);
});

test("the first run event finishes an unbound new-session startup", () => {
  const current = createStartupProgress(3, null);

  assert.equal(finishStartupForRun(current, "new-session"), null);
});

test("a failed command only finishes progress for its own session", () => {
  const current = createStartupProgress(4, "session-a");

  assert.equal(finishStartupForSession(current, "session-b"), current);
  assert.equal(finishStartupForSession(current, "session-a"), null);
});
