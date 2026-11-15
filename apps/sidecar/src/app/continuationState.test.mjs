import assert from "node:assert/strict";
import test from "node:test";
import { shouldShowContinue } from "./continuationState.ts";

for (const resolution of [
  { kind: "interrupted", detail: "user" },
  { kind: "interrupted", detail: "process_lost" },
  { kind: "limited", detail: "provider_budget" },
  {
    kind: "failed",
    detail: { kind: "empty_reply", message: "No visible answer" },
  },
  {
    kind: "failed",
    detail: { kind: "cleanup_failed", message: "Cleanup failed" },
  },
]) {
  test(`durable ${resolution.kind}/${typeof resolution.detail === "string" ? resolution.detail : resolution.detail.kind} permits continuation after reopening`, () => {
    const run = { runId: "run", resolution };
    assert.equal(shouldShowContinue({ run, runIsRunning: false }), true);
    assert.equal(shouldShowContinue({ run, runIsRunning: true }), false);
  });
}
test("completed, unsettled and absent runs do not offer continuation", () => {
  for (const run of [
    null,
    { runId: "run", resolution: null },
    { runId: "run", resolution: { kind: "completed" } },
  ]) {
    assert.equal(shouldShowContinue({ run, runIsRunning: false }), false);
  }
});
