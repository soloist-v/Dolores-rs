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
  autoCollapsedRunId: string | null;
};

const LEGACY_UNASSIGNED_RUN_ID = "__legacy_unassigned__";

export function createAgentPlanPanelState(): AgentPlanPanelState {
  return {
    plan: null,
    visible: false,
    collapsed: false,
    activeRunId: null,
    awaitingNewPlan: false,
    baselineVersion: null,
    terminalState: null,
    autoCollapsedRunId: null,
  };
}

export function submitAgentPlanTask(state: AgentPlanPanelState): AgentPlanPanelState {
  return {
    ...state,
    visible: false,
    collapsed: false,
    activeRunId: null,
    awaitingNewPlan: true,
    baselineVersion: state.plan?.version ?? null,
    terminalState: null,
    autoCollapsedRunId: null,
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
    visible: Boolean(state.plan?.items.length),
    awaitingNewPlan: false,
    baselineVersion: null,
  };
}

export function applyAgentPlanRunState(
  state: AgentPlanPanelState,
  runId: string,
  runState: AgentRunState,
): AgentPlanPanelState {
  if (runState === "running") {
    const startsNewRun = state.plan?.run_id !== runId;
    return {
      ...state,
      visible: startsNewRun ? false : state.visible,
      collapsed: startsNewRun ? false : state.collapsed,
      activeRunId: runId,
      awaitingNewPlan: startsNewRun || state.awaitingNewPlan,
      baselineVersion:
        startsNewRun && state.baselineVersion == null
          ? state.plan?.version ?? null
          : state.baselineVersion,
      terminalState: null,
      autoCollapsedRunId: startsNewRun ? null : state.autoCollapsedRunId,
    };
  }

  if (state.activeRunId !== runId) {
    return state;
  }

  const terminalState = runState === "completed" ? "completed" : "failed";
  const matchingPlan = state.plan?.run_id === runId;
  const shouldAutoCollapse =
    terminalState === "completed" &&
    matchingPlan &&
    isPlanComplete(state.plan) &&
    state.autoCollapsedRunId !== runId;
  return {
    ...state,
    collapsed: terminalState === "failed" ? false : shouldAutoCollapse || state.collapsed,
    terminalState,
    autoCollapsedRunId: shouldAutoCollapse ? runId : state.autoCollapsedRunId,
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
    return { ...state, plan: null, visible: false, collapsed: false };
  }

  if (state.awaitingNewPlan) {
    const isNewer = state.baselineVersion == null || plan.version > state.baselineVersion;
    const matchesRun = state.activeRunId == null || plan.run_id === state.activeRunId;
    if (!isNewer || !matchesRun) {
      return state;
    }
    const completedBeforePlan =
      state.terminalState === "completed" && isPlanComplete(plan);
    return {
      ...state,
      plan,
      visible: plan.items.length > 0,
      collapsed: completedBeforePlan,
      activeRunId: plan.run_id,
      awaitingNewPlan: false,
      baselineVersion: null,
      autoCollapsedRunId: completedBeforePlan ? plan.run_id : null,
    };
  }

  const sameRun = state.plan?.run_id === plan.run_id;
  const initialIdlePlan = state.plan == null && state.activeRunId == null;
  const collapseHistoricalPlan =
    initialIdlePlan &&
    (isPlanComplete(plan) || plan.run_id === LEGACY_UNASSIGNED_RUN_ID);
  const shouldAutoCollapse =
    state.terminalState === "completed" &&
    state.activeRunId === plan.run_id &&
    isPlanComplete(plan) &&
    state.autoCollapsedRunId !== plan.run_id;
  return {
    ...state,
    plan,
    visible: plan.items.length > 0,
    collapsed: sameRun
      ? shouldAutoCollapse || state.collapsed
      : collapseHistoricalPlan,
    activeRunId: sameRun ? state.activeRunId : plan.run_id,
    terminalState: sameRun ? state.terminalState : null,
    autoCollapsedRunId: shouldAutoCollapse || collapseHistoricalPlan
      ? plan.run_id
      : sameRun
        ? state.autoCollapsedRunId
        : null,
  };
}

export function toggleAgentPlan(state: AgentPlanPanelState): AgentPlanPanelState {
  if (!state.plan) {
    return state;
  }
  return {
    ...state,
    collapsed: !state.collapsed,
    autoCollapsedRunId: state.collapsed ? state.plan.run_id : state.autoCollapsedRunId,
  };
}

export function isPlanComplete(plan: AgentPlan | null): boolean {
  return Boolean(plan?.items.length) && plan!.items.every((item) => item.status === "completed");
}
