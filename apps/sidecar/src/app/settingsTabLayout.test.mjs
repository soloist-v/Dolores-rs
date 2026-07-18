import assert from "node:assert/strict";
import test from "node:test";

import { visibleSettingsTabCount } from "./settingsTabLayout.ts";

test("all tabs remain visible when the toolbar has enough room", () => {
  assert.equal(visibleSettingsTabCount([70, 60, 65, 45, 50], 58, 310, 5), 5);
});

test("rightmost tabs move into More until the layout fits", () => {
  assert.equal(visibleSettingsTabCount([70, 60, 65, 45, 50], 58, 225, 5), 2);
});

test("More can be the only visible navigation control", () => {
  assert.equal(visibleSettingsTabCount([70, 60], 58, 60, 5), 0);
});

test("the fit calculation includes gaps and the More trigger", () => {
  assert.equal(visibleSettingsTabCount([50, 50, 50], 40, 150, 10), 1);
  assert.equal(visibleSettingsTabCount([50, 50, 50], 40, 160, 10), 2);
});
