import test from "node:test";
import assert from "node:assert/strict";

import { timelineItemKey } from "./timelineItemKey.ts";

test("assistant and tool projections from one conversation have different keys", () => {
  const assistant = {
    id: 42,
    sessionId: "session-a",
    partIndex: 42,
    kind: "assistant",
  };
  const tool = {
    ...assistant,
    partIndex: 42_000,
    kind: "tool",
    toolCallId: "call-1",
  };

  assert.notEqual(timelineItemKey(assistant), timelineItemKey(tool));
});

test("multiple tool projections from one conversation have different keys", () => {
  const first = {
    id: 42,
    sessionId: "session-a",
    partIndex: 42_000,
    kind: "tool",
    toolCallId: "call-1",
  };
  const second = {
    ...first,
    partIndex: 42_001,
    toolCallId: "call-2",
  };

  assert.notEqual(timelineItemKey(first), timelineItemKey(second));
});

test("a streaming part keeps its identity while its content grows", () => {
  const first = {
    id: Number.MIN_SAFE_INTEGER,
    sessionId: "session-a",
    partIndex: 10,
    kind: "assistant",
    metadata: { streaming: true },
  };
  const updated = { ...first, content: "more text" };

  assert.equal(timelineItemKey(first), timelineItemKey(updated));
});

test("multiple thinking and text parts of one conversation keep separate identities", () => {
  const first = {
    id: 42,
    sessionId: "session-a",
    partIndex: 0,
    kind: "assistant",
  };
  assert.notEqual(
    timelineItemKey(first),
    timelineItemKey({ ...first, partIndex: 2 }),
  );
  assert.notEqual(
    timelineItemKey({ ...first, metadata: { streaming: true } }),
    timelineItemKey({ ...first, partIndex: 2, metadata: { streaming: true } }),
  );
});
