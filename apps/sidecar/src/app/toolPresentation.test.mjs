import test from "node:test";
import assert from "node:assert/strict";

import {
  selectToolIcon,
  toolStatusIndicator,
} from "./toolPresentation.ts";

test("maps tool status text to compact semantic symbols", () => {
  assert.deepEqual(toolStatusIndicator("ready"), { symbol: "✅", label: "Completed" });
  assert.deepEqual(toolStatusIndicator("in-progress"), { symbol: "⏳", label: "Running" });
  assert.deepEqual(toolStatusIndicator("pending"), { symbol: "⏸️", label: "Waiting" });
  assert.deepEqual(toolStatusIndicator("error"), { symbol: "❌", label: "Failed" });
  assert.deepEqual(toolStatusIndicator("interrupted"), { symbol: "⏹️", label: "Stopped" });
  assert.deepEqual(toolStatusIndicator("custom"), { symbol: "❔", label: "custom" });
});

test("selects a themed icon and falls back to an unthemed icon", () => {
  const icons = [
    { src: "generic.png" },
    { src: "dark.png", theme: "dark" },
  ];
  assert.equal(selectToolIcon(icons, "dark")?.src, "dark.png");
  assert.equal(selectToolIcon(icons, "light")?.src, "generic.png");
  assert.equal(selectToolIcon([{ src: "  " }], "light"), null);
});
