import test from "node:test";
import assert from "node:assert/strict";
import { queueTimelineRefresh } from "./timelineRefresh.ts";

const change = (entityId, extra = {}) => ({
  entityKind: "timeline",
  entityId,
  ...extra,
});
const queue = (events) =>
  events.reduce(
    (pending, event) => queueTimelineRefresh(pending, "session-a", event),
    null,
  );

test("only positive safe message IDs produce an entry refresh", () => {
  for (const id of [
    null,
    undefined,
    "",
    "0",
    "-1",
    "1.5",
    "invalid",
    "9007199254740992",
  ]) {
    assert.equal(queue([change(id)]).scope.kind, "tail", String(id));
  }
  const scope = queue([change("42")]).scope;
  assert.equal(scope.kind, "entries");
  assert.deepEqual([...scope.conversationIds], [42]);
});

test("whole-session refresh dominates targeted messages in either event order", () => {
  for (const event of [
    change(null),
    change("0"),
    { entityKind: "session" },
    { entityKind: "tool_invocation" },
  ]) {
    for (const events of [
      [event, change("42")],
      [change("42"), event],
    ]) {
      assert.equal(queue(events).scope.kind, "tail");
    }
  }
});

test("specific message refreshes union IDs without mutating the previous batch", () => {
  const before = queue([change("4")]);
  const next = queueTimelineRefresh(before, "session-a", change("5"));
  assert.deepEqual([...before.scope.conversationIds], [4]);
  assert.deepEqual([...next.scope.conversationIds], [4, 5]);
});

test("coalescing retains the highest committed watermark in one generation", () => {
  const source = (commitSeq) => ({ generation: "store-a", commitSeq });
  const scope = queue([
    change(null, { source: source(260) }),
    change("42"),
    change(null, { source: source(265) }),
    change(null, { source: source(261) }),
    { entityKind: "session" },
  ]).scope;
  assert.equal(scope.kind, "tail");
  assert.deepEqual(scope.minimum, source(265));
});

test("a new session or database generation replaces the old watermark", () => {
  const before = queue([
    change(null, { source: { generation: "old", commitSeq: 999 } }),
  ]);
  const next = queueTimelineRefresh(
    before,
    "session-a",
    change(null, {
      source: { generation: "new", commitSeq: 2 },
    }),
  );
  assert.deepEqual(next.scope.minimum, { generation: "new", commitSeq: 2 });
  assert.deepEqual(queueTimelineRefresh(before, "session-b", change("1")), {
    sessionId: "session-b",
    scope: { kind: "entries", conversationIds: new Set([1]) },
  });
});
