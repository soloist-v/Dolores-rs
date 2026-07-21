import test from "node:test";
import assert from "node:assert/strict";

import { mergeStreamPreviewDelta } from "./streamPreviewState.ts";

function preview(text, cursor, reasoning = "") {
  return { sessionId: "session-a", text, reasoning, cursor };
}

test("sequential cursor pages append exactly once", () => {
  const first = mergeStreamPreviewDelta(null, preview("one", "1"), null);
  const second = mergeStreamPreviewDelta(first.preview, preview("two", "2"), "1");

  assert.equal(first.applied, true);
  assert.equal(second.applied, true);
  assert.deepEqual(second.preview, preview("onetwo", "2"));
});

test("a second response fetched from a consumed cursor is rejected", () => {
  const current = preview("onetwo", "2");
  const stale = mergeStreamPreviewDelta(current, preview("two", "2"), "1");

  assert.equal(stale.applied, false);
  assert.equal(stale.preview, current);
});

test("empty pages retain their cursor so the next request stays incremental", () => {
  const result = mergeStreamPreviewDelta(null, preview("", "4"), null);

  assert.equal(result.applied, true);
  assert.deepEqual(result.preview, preview("", "4"));
});

test("legitimate repeated and whitespace-only deltas are preserved", () => {
  const repeated = mergeStreamPreviewDelta(
    preview("实际", "1"),
    preview("实际", "2"),
    "1",
  );
  const whitespace = mergeStreamPreviewDelta(
    repeated.preview,
    preview(" \n", "3"),
    "2",
  );

  assert.deepEqual(whitespace.preview, preview("实际实际 \n", "3"));
});

test("a delayed response cannot resurrect a cleared preview", () => {
  const result = mergeStreamPreviewDelta(null, preview("late", "7"), "6");

  assert.equal(result.applied, false);
  assert.equal(result.preview, null);
});
