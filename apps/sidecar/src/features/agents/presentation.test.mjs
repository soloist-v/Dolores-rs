import test from "node:test";
import assert from "node:assert/strict";
import { treeRows, activityLabel } from "./presentation.ts";
const entry = (id, parent_id) => ({ agent: { id, parent_id } });

test("agent trees retain unordered descendants, orphans and cycles exactly once", () => {
  const entries = [
    entry("grandchild", "child"),
    entry("child", "root"),
    entry("root", null),
    entry("orphan", "missing"),
    entry("a", "b"),
    entry("b", "a"),
  ];
  assert.deepEqual(
    treeRows(entries).map(({ entry, depth }) => [entry.agent.id, depth]),
    [
      ["root", 0],
      ["child", 1],
      ["grandchild", 2],
      ["orphan", 0],
      ["a", 0],
      ["b", 1],
    ],
  );
});
test("activity labels distinguish waiting, idle and lifecycle completion", () => {
  assert.equal(activityLabel("awaiting_messages"), "Waiting for messages");
  assert.equal(activityLabel("joining_children"), "Waiting for agents");
  assert.equal(activityLabel("idle"), "Idle");
  assert.equal(activityLabel("closed"), "Closed");
});
