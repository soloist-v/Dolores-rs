import test from "node:test";
import assert from "node:assert/strict";

import {
  beginTimelineOlder,
  beginTimelineOpen,
  completeTimelineOlder,
  completeTimelineOpen,
  createTimelineWindowState,
  reconcileTimelineEntries,
  reconcileTimelineTail,
  replaceTimelineAfterTruncate,
  selectTimelineItems,
  timelineRequestToken,
} from "./timelineWindowState.ts";

function item(id, part = "message") {
  return { id, part };
}

function openWindow(items, olderCursor = null) {
  const loading = beginTimelineOpen(createTimelineWindowState(), "session-a");
  return completeTimelineOpen(loading, timelineRequestToken(loading), items, olderCursor);
}

test("older pages prepend and move the absolute Virtuoso index", () => {
  const opened = openWindow([item(3), item(4)], "3");
  const request = beginTimelineOlder(opened);
  const completed = completeTimelineOlder(
    request.state,
    request.token,
    [item(1), item(2, "text"), item(2, "tool")],
    null,
  );

  assert.deepEqual(selectTimelineItems(completed).map((value) => value.id), [1, 2, 2, 3, 4]);
  assert.equal(completed.firstItemIndex, opened.firstItemIndex - 3);
  assert.equal(completed.olderCursor, null);
});

test("an invisible page advances the cursor without moving the render index", () => {
  const opened = openWindow([item(10)], "10");
  const request = beginTimelineOlder(opened);
  const completed = completeTimelineOlder(request.state, request.token, [], "5");

  assert.equal(completed.olderCursor, "5");
  assert.equal(completed.firstItemIndex, opened.firstItemIndex);
});

test("tail reconciliation never removes loaded history", () => {
  const opened = openWindow([item(1), item(2), item(3)], null);
  const token = timelineRequestToken(opened);
  const reconciled = reconcileTimelineTail(opened, token, [item(3, "updated"), item(4)], null);

  assert.deepEqual(
    selectTimelineItems(reconciled).map((value) => [value.id, value.part]),
    [[1, "message"], [2, "message"], [3, "updated"], [4, "message"]],
  );
});

test("targeted reconciliation replaces the complete conversation projection", () => {
  const opened = openWindow([item(1), item(2, "text"), item(2, "tool"), item(3)], null);
  const reconciled = reconcileTimelineEntries(opened, timelineRequestToken(opened), [
    { conversationId: 2, items: [item(2, "replacement")] },
  ]);

  assert.deepEqual(
    selectTimelineItems(reconciled).map((value) => [value.id, value.part]),
    [[1, "message"], [2, "replacement"], [3, "message"]],
  );
});

test("responses from a stale session generation are ignored", () => {
  const loadingA = beginTimelineOpen(createTimelineWindowState(), "session-a");
  const staleToken = timelineRequestToken(loadingA);
  const loadingB = beginTimelineOpen(loadingA, "session-b");
  const unchanged = completeTimelineOpen(loadingB, staleToken, [item(1)], null);

  assert.equal(unchanged, loadingB);
  assert.equal(unchanged.sessionId, "session-b");
  assert.deepEqual(selectTimelineItems(unchanged), []);
});

test("the first successful initial response wins within one generation", () => {
  const loading = beginTimelineOpen(createTimelineWindowState(), "session-a");
  const token = timelineRequestToken(loading);
  const first = completeTimelineOpen(loading, token, [item(1), item(2)], "1");
  const lateSnapshot = completeTimelineOpen(first, token, [item(1)], null);

  assert.equal(lateSnapshot, first);
  assert.deepEqual(selectTimelineItems(lateSnapshot).map((value) => value.id), [1, 2]);
});

test("truncate creates a new generation and authoritative window", () => {
  const opened = openWindow([item(1), item(2), item(3)], "1");
  const replaced = replaceTimelineAfterTruncate(opened, "session-a", [item(1)]);

  assert.equal(replaced.generation, opened.generation + 1);
  assert.equal(replaced.olderCursor, null);
  assert.deepEqual(selectTimelineItems(replaced).map((value) => value.id), [1]);
});
