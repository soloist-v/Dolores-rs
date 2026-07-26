import assert from "node:assert/strict";
import test from "node:test";

import {
  hasPassedSessionDetachThreshold,
  isScreenPointOutsideBounds,
} from "./sessionDetachDrag.ts";

test("session detachment starts only after the pointer crosses the drag threshold", () => {
  assert.equal(hasPassedSessionDetachThreshold({ x: 100, y: 100 }, { x: 105, y: 105 }), false);
  assert.equal(hasPassedSessionDetachThreshold({ x: 100, y: 100 }, { x: 108, y: 100 }), true);
});

test("points on any side outside the window bounds detach the session", () => {
  const bounds = { left: 100, top: 50, width: 400, height: 600 };

  assert.equal(isScreenPointOutsideBounds({ x: 99, y: 200 }, bounds), true);
  assert.equal(isScreenPointOutsideBounds({ x: 500, y: 200 }, bounds), true);
  assert.equal(isScreenPointOutsideBounds({ x: 200, y: 49 }, bounds), true);
  assert.equal(isScreenPointOutsideBounds({ x: 200, y: 650 }, bounds), true);
  assert.equal(isScreenPointOutsideBounds({ x: 100, y: 50 }, bounds), false);
  assert.equal(isScreenPointOutsideBounds({ x: 499, y: 649 }, bounds), false);
});

test("negative monitor coordinates are handled without normalization", () => {
  const bounds = { left: -800, top: -200, width: 800, height: 1000 };

  assert.equal(isScreenPointOutsideBounds({ x: -1, y: 0 }, bounds), false);
  assert.equal(isScreenPointOutsideBounds({ x: 0, y: 0 }, bounds), true);
});
