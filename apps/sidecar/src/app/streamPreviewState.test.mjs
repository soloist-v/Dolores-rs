import test from "node:test";
import assert from "node:assert/strict";

import { mergeStreamPreviewDelta } from "./streamPreviewState.ts";

function preview(text, cursor, reasoning = "") {
  return {
    sessionId: "session-a",
    parts: [
      ...(reasoning ? [{ kind: "reasoning", text: reasoning }] : []),
      ...(text ? [{ kind: "text", text }] : []),
    ],
    cursor,
  };
}

test("sequential cursor pages append exactly once", () => {
  const first = mergeStreamPreviewDelta(null, preview("one", "1"), null);
  const second = mergeStreamPreviewDelta(
    first.preview,
    preview("two", "2"),
    "1",
  );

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

test("interleaved thinking and text retain their order across cursor pages", () => {
  const first = {
    sessionId: "session-a",
    parts: [
      { kind: "reasoning", text: "think one" },
      { kind: "text", text: "progress" },
    ],
    cursor: "1",
  };
  const next = {
    sessionId: "session-a",
    parts: [
      { kind: "text", text: " continued" },
      { kind: "reasoning", text: "think two" },
      { kind: "text", text: "answer" },
    ],
    cursor: "2",
  };
  const result = mergeStreamPreviewDelta(first, next, "1");
  assert.deepEqual(result.preview.parts, [
    { kind: "reasoning", text: "think one" },
    { kind: "text", text: "progress continued" },
    { kind: "reasoning", text: "think two" },
    { kind: "text", text: "answer" },
  ]);
  assert.equal(first.parts[1].text, "progress");
});

test("a durable cursor for a new Work replaces the previous preview", () => {
  const old = preview("previous work", "work-a:42");
  const delta = { ...preview("new work", "work-b:1"), reset: true };
  const result = mergeStreamPreviewDelta(old, delta, old.cursor);
  assert.equal(result.applied, true);
  assert.deepEqual(result.preview.parts, [{ kind: "text", text: "new work" }]);
});

test("a sealed Work clears visible preview without replaying its prefix", () => {
  const old = preview("sealed response", "work-a:42");
  const result = mergeStreamPreviewDelta(old, { ...preview("", null), reset: true }, old.cursor);
  assert.deepEqual(result.preview.parts, []);
  assert.equal(result.preview.cursor, null);
});
