import test from "node:test";
import assert from "node:assert/strict";

import { toolEmojiFromMetadata } from "./toolEmoji.ts";

test("reads the emoji for the matching parallel tool call", () => {
  const metadata = {
    tool_calls: {
      call_1: { emoji: "📖" },
      call_2: { emoji: "🖥️" },
    },
  };

  assert.equal(toolEmojiFromMetadata(metadata, "call_2"), "🖥️");
});

test("falls back for missing, malformed, or empty emoji metadata", () => {
  assert.equal(toolEmojiFromMetadata(null, "call_1"), "⚡");
  assert.equal(toolEmojiFromMetadata({ tool_calls: [] }, "call_1"), "⚡");
  assert.equal(
    toolEmojiFromMetadata({ tool_calls: { call_1: { emoji: "  " } } }, "call_1"),
    "⚡",
  );
  assert.equal(toolEmojiFromMetadata({ tool_calls: {} }, null), "⚡");
});
