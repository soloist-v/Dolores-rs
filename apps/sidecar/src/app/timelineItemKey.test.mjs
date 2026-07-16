import test from "node:test";
import assert from "node:assert/strict";

import { timelineItemKey } from "./timelineItemKey.ts";

test("assistant and tool projections from one conversation have different keys", () => {
  const assistant = {
    id: 42,
    sessionId: "session-a",
    itemSeq: 42,
    kind: "assistant",
  };
  const tool = {
    ...assistant,
    itemSeq: 42_000,
    kind: "tool",
    toolCallId: "call-1",
  };

  assert.notEqual(timelineItemKey(assistant), timelineItemKey(tool));
});

test("multiple tool projections from one conversation have different keys", () => {
  const first = {
    id: 42,
    sessionId: "session-a",
    itemSeq: 42_000,
    kind: "tool",
    toolCallId: "call-1",
  };
  const second = {
    ...first,
    itemSeq: 42_001,
    toolCallId: "call-2",
  };

  assert.notEqual(timelineItemKey(first), timelineItemKey(second));
});

test("a streaming row keeps its identity while the timeline tail advances", () => {
  const first = {
    id: Number.MIN_SAFE_INTEGER,
    sessionId: "session-a",
    itemSeq: 10,
    kind: "assistant",
    metadata: { streaming: true },
  };
  const updated = { ...first, itemSeq: 20 };

  assert.equal(timelineItemKey(first), timelineItemKey(updated));
});
