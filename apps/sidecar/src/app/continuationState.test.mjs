import assert from "node:assert/strict";
import test from "node:test";

import { shouldShowContinue } from "./continuationState.ts";

const user = { kind: "user", role: "user", status: "completed" };
const completedAssistant = {
  kind: "assistant",
  role: "assistant",
  status: "completed",
  metadata: { is_end: true },
};

test("shows Continue when the persisted timeline ends with a user message", () => {
  assert.equal(shouldShowContinue({
    timeline: [completedAssistant, user],
    hasRunFailure: false,
    runIsRunning: false,
  }), true);
});

test("shows Continue for an in-memory run failure", () => {
  assert.equal(shouldShowContinue({
    timeline: [completedAssistant],
    hasRunFailure: true,
    runIsRunning: false,
  }), true);
});

test("shows Continue for an unfinished assistant response", () => {
  assert.equal(shouldShowContinue({
    timeline: [{
      kind: "assistant",
      role: "assistant",
      status: "ready",
      metadata: { is_end: false },
    }],
    hasRunFailure: false,
    runIsRunning: false,
  }), true);
});

test("hides Continue after a completed assistant response", () => {
  assert.equal(shouldShowContinue({
    timeline: [user, completedAssistant],
    hasRunFailure: false,
    runIsRunning: false,
  }), false);
});

test("hides Continue while a run is active", () => {
  assert.equal(shouldShowContinue({
    timeline: [user],
    hasRunFailure: true,
    runIsRunning: true,
  }), false);
});
