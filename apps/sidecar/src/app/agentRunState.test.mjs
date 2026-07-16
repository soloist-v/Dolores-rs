import test from "node:test";
import assert from "node:assert/strict";

import { applyAgentRunState } from "./agentRunState.ts";

test("running and terminal events update the matching session", () => {
  const running = applyAgentRunState({}, {
    sessionId: "session-a",
    runId: "run-1",
    state: "running",
  });
  const completed = applyAgentRunState(running, {
    sessionId: "session-a",
    runId: "run-1",
    state: "completed",
  });

  assert.deepEqual(completed["session-a"], {
    runId: "run-1",
    state: "completed",
  });
});

test("a delayed terminal event cannot finish a newer run", () => {
  const current = {
    "session-a": { runId: "run-2", state: "running" },
  };
  const updated = applyAgentRunState(current, {
    sessionId: "session-a",
    runId: "run-1",
    state: "failed",
  });

  assert.equal(updated, current);
});

test("run state is tracked independently for each session", () => {
  const first = applyAgentRunState({}, {
    sessionId: "session-a",
    runId: "run-a",
    state: "running",
  });
  const second = applyAgentRunState(first, {
    sessionId: "session-b",
    runId: "run-b",
    state: "running",
  });

  assert.equal(second["session-a"].state, "running");
  assert.equal(second["session-b"].state, "running");
});
