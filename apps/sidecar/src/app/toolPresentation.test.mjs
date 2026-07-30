import test from "node:test";
import assert from "node:assert/strict";

import {
  selectToolIcon,
  toolOriginFromMetadata,
  toolOriginKey,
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

test("reads the matching MCP origin from parallel tool metadata", () => {
  const metadata = {
    tool_calls: {
      call_1: { origin: { kind: "built_in", tool_name: "read_file" } },
      call_2: {
        origin: {
          kind: "mcp",
          server_id: "github",
          remote_tool_name: "search_code",
        },
      },
    },
  };
  const origin = toolOriginFromMetadata(metadata, "call_2");
  assert.deepEqual(origin, {
    kind: "mcp",
    server_id: "github",
    remote_tool_name: "search_code",
  });
  assert.equal(toolOriginKey(origin), '["mcp","github","search_code"]');
});

test("rejects malformed origins", () => {
  assert.equal(toolOriginFromMetadata(null, "call_1"), null);
  assert.equal(
    toolOriginFromMetadata(
      { tool_calls: { call_1: { origin: { kind: "mcp", server_id: "github" } } } },
      "call_1",
    ),
    null,
  );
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
