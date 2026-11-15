import assert from "node:assert/strict";
import test from "node:test";

import {
  applyAgentPlanRefresh,
  applyAgentPlanRunState,
  createAgentPlanPanelState,
  hideCompletedAgentPlan,
  submitAgentPlanTask,
  toggleAgentPlan,
} from "./agentPlanState.ts";

function plan(runId, version, statuses = ["pending"]) {
  return {
    session_id: "session-1",
    run_id: runId,
    version,
    explanation: null,
    items: statuses.map((status, index) => ({
      step: `Step ${index + 1}`,
      status,
    })),
    updated_at: "2026-07-29T00:00:00Z",
  };
}

test("a submitted task hides the old plan until a newer matching plan arrives", () => {
  let state = applyAgentPlanRefresh(
    createAgentPlanPanelState(),
    plan("run-1", 3),
  );
  state = submitAgentPlanTask(state);
  assert.equal(state.visible, false);

  state = applyAgentPlanRefresh(state, plan("run-1", 3));
  assert.equal(state.visible, false);

  state = applyAgentPlanRunState(state, "run-2", "running");
  state = applyAgentPlanRefresh(state, plan("run-3", 4));
  assert.equal(state.visible, false);

  state = applyAgentPlanRefresh(state, plan("run-2", 4));
  assert.equal(state.visible, true);
  assert.equal(state.collapsed, true);
});

test("a completed run schedules and then hides its plan", () => {
  let state = applyAgentPlanRunState(
    createAgentPlanPanelState(),
    "run-1",
    "running",
  );
  state = applyAgentPlanRefresh(
    state,
    plan("run-1", 1, ["in_progress", "pending"]),
  );
  state = applyAgentPlanRunState(state, "run-1", "completed");
  assert.equal(state.collapsed, true);
  assert.equal(state.visible, true);
  assert.equal(state.pendingHideRunId, "run-1");

  state = applyAgentPlanRefresh(
    state,
    plan("run-1", 2, ["completed", "completed"]),
  );
  state = hideCompletedAgentPlan(state, "run-1");
  assert.equal(state.visible, false);
  assert.equal(state.hiddenCompletedRunId, "run-1");

  state = applyAgentPlanRefresh(
    state,
    plan("run-1", 3, ["completed", "completed"]),
  );
  assert.equal(state.visible, false);
});

test("a final plan received before the terminal event waits for delayed hiding", () => {
  let state = applyAgentPlanRunState(
    createAgentPlanPanelState(),
    "run-1",
    "running",
  );
  state = applyAgentPlanRefresh(state, plan("run-1", 1, ["completed"]));
  assert.equal(state.collapsed, true);
  state = applyAgentPlanRunState(state, "run-1", "completed");
  assert.equal(state.visible, true);
  assert.equal(state.pendingHideRunId, "run-1");
});

test("opening an idle completed plan hides it while a legacy plan starts collapsed", () => {
  const complete = applyAgentPlanRefresh(
    createAgentPlanPanelState(),
    plan("run-1", 1, ["completed"]),
  );
  assert.equal(complete.visible, false);
  assert.equal(complete.hiddenCompletedRunId, "run-1");

  const legacy = applyAgentPlanRefresh(
    createAgentPlanPanelState(),
    plan("__legacy_unassigned__", 1, ["pending"]),
  );
  assert.equal(legacy.collapsed, true);
});

test("a new run clears the previous completed-run suppression", () => {
  let state = applyAgentPlanRunState(
    createAgentPlanPanelState(),
    "run-1",
    "running",
  );
  state = applyAgentPlanRefresh(state, plan("run-1", 1, ["completed"]));
  state = applyAgentPlanRunState(state, "run-1", "completed");
  state = hideCompletedAgentPlan(state, "run-1");

  state = applyAgentPlanRunState(state, "run-2", "running");
  state = applyAgentPlanRefresh(state, plan("run-2", 2, ["in_progress"]));
  assert.equal(state.visible, true);
  assert.equal(state.hiddenCompletedRunId, null);
});

test("a stale completion timer cannot hide a newer run's plan", () => {
  let state = applyAgentPlanRunState(
    createAgentPlanPanelState(),
    "run-1",
    "running",
  );
  state = applyAgentPlanRefresh(state, plan("run-1", 1, ["completed"]));
  state = applyAgentPlanRunState(state, "run-1", "completed");

  state = applyAgentPlanRunState(state, "run-2", "running");
  state = applyAgentPlanRefresh(state, plan("run-2", 2, ["in_progress"]));
  const unchanged = hideCompletedAgentPlan(state, "run-1");
  assert.equal(unchanged, state);
  assert.equal(unchanged.visible, true);
});

test("a delayed terminal event from an older run does not change the current plan", () => {
  let state = applyAgentPlanRunState(
    createAgentPlanPanelState(),
    "run-2",
    "running",
  );
  state = applyAgentPlanRefresh(state, plan("run-2", 2));
  const unchanged = applyAgentPlanRunState(state, "run-1", "completed");
  assert.equal(unchanged, state);
});

test("failed runs remain available as a compact banner", () => {
  let state = applyAgentPlanRunState(
    createAgentPlanPanelState(),
    "run-1",
    "running",
  );
  state = applyAgentPlanRefresh(state, plan("run-1", 1));
  assert.equal(state.collapsed, true);
  state = applyAgentPlanRunState(state, "run-1", "failed");
  assert.equal(state.visible, true);
  assert.equal(state.collapsed, true);
  assert.equal(state.pendingHideRunId, null);
});

test("a user-pinned task list stays open when the run fails", () => {
  let state = applyAgentPlanRunState(
    createAgentPlanPanelState(),
    "run-1",
    "running",
  );
  state = applyAgentPlanRefresh(state, plan("run-1", 1));
  state = toggleAgentPlan(state);
  assert.equal(state.collapsed, false);
  state = applyAgentPlanRunState(state, "run-1", "failed");
  assert.equal(state.visible, true);
  assert.equal(state.collapsed, false);
  assert.equal(state.pendingHideRunId, null);
});

test("draining a run keeps its plan visible until the terminal result", () => {
  let state = applyAgentPlanRunState(
    createAgentPlanPanelState(),
    "run-1",
    "running",
  );
  state = applyAgentPlanRefresh(state, plan("run-1", 1, ["in_progress"]));
  assert.equal(applyAgentPlanRunState(state, "run-1", "stopping"), state);
  assert.equal(applyAgentPlanRunState(state, "run-1", "finalizing"), state);
});
