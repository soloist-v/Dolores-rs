import assert from "node:assert/strict";
import test from "node:test";

import {
  applyContextRecoveryState,
  clearContextRecovery,
} from "./contextRecoveryState.ts";

test("start creates one transient recovery per session", () => {
  const started = applyContextRecoveryState(
    {},
    { sessionId: "session-a", state: "start" },
    123,
  );
  assert.deepEqual(started, {
    "session-a": {
      sessionId: "session-a",
      startedAt: 123,
      events: [
        { sequence: 0, message: "Context recovery started", timestamp: 123 },
      ],
    },
  });

  const duplicate = applyContextRecoveryState(
    started,
    { sessionId: "session-a", state: "start" },
    999,
  );
  assert.equal(duplicate, started);
  assert.equal(duplicate["session-a"].startedAt, 123);
});

test("end removes only the matching transient recovery", () => {
  const current = {
    "session-a": { sessionId: "session-a", startedAt: 1, events: [] },
    "session-b": { sessionId: "session-b", startedAt: 2, events: [] },
  };
  const ended = applyContextRecoveryState(current, {
    sessionId: "session-a",
    state: "end",
  });
  assert.deepEqual(ended, {
    "session-b": { sessionId: "session-b", startedAt: 2, events: [] },
  });
});

test("progress appends a bounded, deduplicated timeline to an active recovery", () => {
  let current = applyContextRecoveryState(
    {},
    { sessionId: "session-a", state: "start" },
    10,
  );
  current = applyContextRecoveryState(
    current,
    { sessionId: "session-a", state: "progress", message: "  Loading anchors  " },
    20,
  );
  const duplicate = applyContextRecoveryState(
    current,
    { sessionId: "session-a", state: "progress", message: "Loading anchors" },
    30,
  );
  assert.equal(duplicate, current);
  assert.deepEqual(current["session-a"].events[1], {
    sequence: 1,
    message: "Loading anchors",
    timestamp: 20,
  });

  for (let index = 0; index < 10; index += 1) {
    current = applyContextRecoveryState(
      current,
      { sessionId: "session-a", state: "progress", message: `Step ${index}` },
      40 + index,
    );
  }
  assert.equal(current["session-a"].events.length, 8);
  assert.equal(current["session-a"].events.at(-1).message, "Step 9");
});

test("progress without a matching start is ignored", () => {
  const current = {};
  assert.equal(
    applyContextRecoveryState(current, {
      sessionId: "missing",
      state: "progress",
      message: "Loading anchors",
    }),
    current,
  );
});

test("terminal cleanup is a no-op when no recovery is active", () => {
  const current = {};
  assert.equal(clearContextRecovery(current, "missing"), current);
});
