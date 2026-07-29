import assert from "node:assert/strict";
import test from "node:test";

import {
  applyAgentPlanRefresh,
  applyAgentPlanRunState,
  createAgentPlanPanelState,
  submitAgentPlanTask,
  toggleAgentPlan,
} from "./agentPlanState.ts";

function plan(runId, version, statuses = ["pending"]) {
  return {
    session_id: "session-1",
    run_id: runId,
    version,
    explanation: null,
    items: statuses.map((status, index) => ({ step: `Step ${index + 1}`, status })),
    updated_at: "2026-07-29T00:00:00Z",
  };
}

test("a submitted task hides the old plan until a newer matching plan arrives", () => {
  let state = applyAgentPlanRefresh(createAgentPlanPanelState(), plan("run-1", 3));
  state = submitAgentPlanTask(state);
  assert.equal(state.visible, false);

  state = applyAgentPlanRefresh(state, plan("run-1", 3));
  assert.equal(state.visible, false);

  state = applyAgentPlanRunState(state, "run-2", "running");
  state = applyAgentPlanRefresh(state, plan("run-3", 4));
  assert.equal(state.visible, false);

  state = applyAgentPlanRefresh(state, plan("run-2", 4));
  assert.equal(state.visible, true);
  assert.equal(state.collapsed, false);
});

test("a completed run auto-collapses once after all items complete", () => {
  let state = applyAgentPlanRunState(createAgentPlanPanelState(), "run-1", "running");
  state = applyAgentPlanRefresh(state, plan("run-1", 1, ["in_progress", "pending"]));
  state = applyAgentPlanRunState(state, "run-1", "completed");
  assert.equal(state.collapsed, false);

  state = applyAgentPlanRefresh(state, plan("run-1", 2, ["completed", "completed"]));
  assert.equal(state.collapsed, true);

  state = toggleAgentPlan(state);
  assert.equal(state.collapsed, false);
  state = applyAgentPlanRefresh(state, plan("run-1", 3, ["completed", "completed"]));
  assert.equal(state.collapsed, false);
});

test("a final plan received before the terminal event collapses when the run completes", () => {
  let state = applyAgentPlanRunState(createAgentPlanPanelState(), "run-1", "running");
  state = applyAgentPlanRefresh(state, plan("run-1", 1, ["completed"]));
  assert.equal(state.collapsed, false);
  state = applyAgentPlanRunState(state, "run-1", "completed");
  assert.equal(state.collapsed, true);
});

test("opening an idle completed or legacy plan starts collapsed", () => {
  const complete = applyAgentPlanRefresh(
    createAgentPlanPanelState(),
    plan("run-1", 1, ["completed"]),
  );
  assert.equal(complete.collapsed, true);

  const legacy = applyAgentPlanRefresh(
    createAgentPlanPanelState(),
    plan("__legacy_unassigned__", 1, ["pending"]),
  );
  assert.equal(legacy.collapsed, true);
});

test("a delayed terminal event from an older run does not change the current plan", () => {
  let state = applyAgentPlanRunState(createAgentPlanPanelState(), "run-2", "running");
  state = applyAgentPlanRefresh(state, plan("run-2", 2));
  const unchanged = applyAgentPlanRunState(state, "run-1", "completed");
  assert.equal(unchanged, state);
});

test("failed runs stay expanded", () => {
  let state = applyAgentPlanRunState(createAgentPlanPanelState(), "run-1", "running");
  state = applyAgentPlanRefresh(state, plan("run-1", 1));
  state = toggleAgentPlan(state);
  assert.equal(state.collapsed, true);
  state = applyAgentPlanRunState(state, "run-1", "failed");
  assert.equal(state.collapsed, false);
});
