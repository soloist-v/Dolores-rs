import test from "node:test";
import assert from "node:assert/strict";

import { applyAgentRunState, isRunActive } from "./agentRunState.ts";

test("durable settlement controls a matching run and survives missing live events", () => {
  const durable = { runId: "run", resolution: { kind: "completed" } };
  assert.equal(isRunActive(durable), false);
  assert.equal(isRunActive(durable, { runId: "run", state: "running" }), false);
  assert.equal(isRunActive({ runId: "run", resolution: null }), true);
  assert.equal(
    isRunActive(
      { runId: "run", resolution: null },
      { runId: "run", state: "completed" },
    ),
    true,
  );
  assert.equal(isRunActive(null), false);
});

test("a newer live run is busy while a delayed old run cannot replace the durable head", () => {
  const old = "01a10000-0000-7000-8000-000000000000";
  const next = "01a10000-0001-7000-8000-000000000000";
  assert.equal(
    isRunActive(
      { runId: old, resolution: { kind: "completed" } },
      { runId: next, state: "running" },
    ),
    true,
  );
  assert.equal(
    isRunActive(
      { runId: next, resolution: { kind: "completed" } },
      { runId: old, state: "running" },
    ),
    false,
  );
});

test("running and terminal events update the matching session", () => {
  const running = applyAgentRunState(
    {},
    {
      sessionId: "session-a",
      runId: "run-1",
      state: "running",
    },
  );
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
  const first = applyAgentRunState(
    {},
    {
      sessionId: "session-a",
      runId: "run-a",
      state: "running",
    },
  );
  const second = applyAgentRunState(first, {
    sessionId: "session-b",
    runId: "run-b",
    state: "running",
  });

  assert.equal(second["session-a"].state, "running");
  assert.equal(second["session-b"].state, "running");
});

test("stopping and finalizing cannot be undone by a late running response", () => {
  for (const state of [
    "stopping",
    "finalizing",
    "interrupted",
    "limited",
    "completed",
    "failed",
  ]) {
    const current = { "session-a": { runId: "run-1", state } };
    assert.equal(
      applyAgentRunState(current, {
        sessionId: "session-a",
        runId: "run-1",
        state: "running",
      }),
      current,
    );
  }
});

test("a delayed stopping notification cannot replace a newer run", () => {
  const current = { "session-a": { runId: "run-2", state: "running" } };
  assert.equal(
    applyAgentRunState(current, {
      sessionId: "session-a",
      runId: "run-1",
      state: "stopping",
    }),
    current,
  );
});
