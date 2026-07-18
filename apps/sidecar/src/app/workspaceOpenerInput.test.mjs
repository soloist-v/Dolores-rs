import assert from "node:assert/strict";
import test from "node:test";

import { insertWorkspaceCommandPath } from "./workspaceOpenerInput.ts";

test("an unfocused command appends the selected path", () => {
  assert.deepEqual(insertWorkspaceCommandPath("env ", "C:/Tools/app.exe", null), {
    value: "env C:/Tools/app.exe",
    caret: 20,
  });
});

test("the selected path is inserted at the captured caret", () => {
  assert.deepEqual(
    insertWorkspaceCommandPath("prefix suffix", "C:/app.exe", { start: 7, end: 7 }),
    { value: "prefix C:/app.exesuffix", caret: 17 },
  );
});

test("the selected path replaces selected command text", () => {
  assert.deepEqual(
    insertWorkspaceCommandPath("run old.exe now", "new.exe", { start: 4, end: 11 }),
    { value: "run new.exe now", caret: 11 },
  );
});

test("stale selection offsets are clamped to the current value", () => {
  assert.deepEqual(
    insertWorkspaceCommandPath("code", "-insiders", { start: 99, end: 120 }),
    { value: "code-insiders", caret: 13 },
  );
});
