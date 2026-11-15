import type { AgentRunState } from "./agentRunState";

export type AgentPlan = {
  session_id: string;
  run_id: string;
  version: number;
  explanation?: string | null;
  items: Array<{
    step: string;
    status: "pending" | "in_progress" | "completed";
  }>;
  updated_at: string;
};

export type AgentPlanPanelState = {
  plan: AgentPlan | null;
  visible: boolean;
  collapsed: boolean;
  activeRunId: string | null;
  awaitingNewPlan: boolean;
  baselineVersion: number | null;
  terminalState: "completed" | "failed" | null;
  pendingHideRunId: string | null;
  hiddenCompletedRunId: string | null;
};

export function createAgentPlanPanelState(): AgentPlanPanelState {
  return {
    plan: null,
    visible: false,
    collapsed: true,
    activeRunId: null,
    awaitingNewPlan: false,
    baselineVersion: null,
    terminalState: null,
    pendingHideRunId: null,
    hiddenCompletedRunId: null,
  };
}

export function submitAgentPlanTask(
  state: AgentPlanPanelState,
): AgentPlanPanelState {
  return {
    ...state,
    visible: false,
    collapsed: true,
    activeRunId: null,
    awaitingNewPlan: true,
    baselineVersion: state.plan?.version ?? null,
    terminalState: null,
    pendingHideRunId: null,
  };
}

export function cancelAgentPlanTaskSubmission(
  state: AgentPlanPanelState,
): AgentPlanPanelState {
  if (!state.awaitingNewPlan || state.activeRunId) {
    return state;
  }
  return {
    ...state,
    awaitingNewPlan: false,
    baselineVersion: null,
    visible:
      Boolean(state.plan?.items.length) &&
      state.plan?.run_id !== state.hiddenCompletedRunId,
  };
}

export function applyAgentPlanRunState(
  state: AgentPlanPanelState,
  runId: string,
  runState: AgentRunState,
): AgentPlanPanelState {
  if (runState === "stopping" || runState === "finalizing") return state;
  if (runState === "running") {
    const startsNewRun = state.plan?.run_id !== runId;
    return {
      ...state,
      visible: startsNewRun ? false : state.visible,
      collapsed: startsNewRun ? true : state.collapsed,
      activeRunId: runId,
      awaitingNewPlan: startsNewRun || state.awaitingNewPlan,
      baselineVersion:
        startsNewRun && state.baselineVersion == null
          ? (state.plan?.version ?? null)
          : state.baselineVersion,
      terminalState: null,
      pendingHideRunId: startsNewRun ? null : state.pendingHideRunId,
      hiddenCompletedRunId: startsNewRun ? null : state.hiddenCompletedRunId,
    };
  }

  if (state.activeRunId !== runId) {
    return state;
  }

  const terminalState = runState === "completed" ? "completed" : "failed";
  return {
    ...state,
    visible:
      terminalState === "failed"
        ? Boolean(state.plan?.items.length)
        : state.visible,
    terminalState,
    pendingHideRunId: terminalState === "completed" ? runId : null,
    hiddenCompletedRunId:
      terminalState === "failed" && state.hiddenCompletedRunId === runId
        ? null
        : state.hiddenCompletedRunId,
  };
}

export function hideCompletedAgentPlan(
  state: AgentPlanPanelState,
  runId: string,
): AgentPlanPanelState {
  if (
    state.activeRunId !== runId ||
    state.terminalState !== "completed" ||
    state.pendingHideRunId !== runId
  ) {
    return state;
  }
  return {
    ...state,
    visible: false,
    pendingHideRunId: null,
    hiddenCompletedRunId: runId,
  };
}

export function applyAgentPlanRefresh(
  state: AgentPlanPanelState,
  plan: AgentPlan | null,
): AgentPlanPanelState {
  if (!plan) {
    if (state.awaitingNewPlan) {
      return state;
    }
    return { ...state, plan: null, visible: false, collapsed: true };
  }

  if (state.awaitingNewPlan) {
    const isNewer =
      state.baselineVersion == null || plan.version > state.baselineVersion;
    const matchesRun =
      state.activeRunId == null || plan.run_id === state.activeRunId;
    if (!isNewer || !matchesRun) {
      return state;
    }
    const hiddenCompletedPlan = state.hiddenCompletedRunId === plan.run_id;
    return {
      ...state,
      plan,
      visible: plan.items.length > 0 && !hiddenCompletedPlan,
      collapsed: true,
      activeRunId: plan.run_id,
      awaitingNewPlan: false,
      baselineVersion: null,
    };
  }

  const sameRun = state.plan?.run_id === plan.run_id;
  const initialIdlePlan = state.plan == null && state.activeRunId == null;
  const historicalCompletedPlan = initialIdlePlan && isPlanComplete(plan);
  const hiddenCompletedPlan =
    state.hiddenCompletedRunId === plan.run_id || historicalCompletedPlan;
  return {
    ...state,
    plan,
    visible: plan.items.length > 0 && !hiddenCompletedPlan,
    collapsed: sameRun ? state.collapsed : true,
    activeRunId: sameRun ? state.activeRunId : plan.run_id,
    terminalState: sameRun ? state.terminalState : null,
    pendingHideRunId: sameRun ? state.pendingHideRunId : null,
    hiddenCompletedRunId: hiddenCompletedPlan
      ? plan.run_id
      : sameRun
        ? state.hiddenCompletedRunId
        : null,
  };
}

export function toggleAgentPlan(
  state: AgentPlanPanelState,
): AgentPlanPanelState {
  if (!state.plan) {
    return state;
  }
  return {
    ...state,
    collapsed: !state.collapsed,
  };
}

export function isPlanComplete(plan: AgentPlan | null): boolean {
  return (
    Boolean(plan?.items.length) &&
    plan!.items.every((item) => item.status === "completed")
  );
}
