import {
  createAgentPlanPanelState,
  hideCompletedAgentPlan,
} from "../../app/agentPlanState";
import { AGENT_PLAN_HIDE_DELAY_MS } from "../../lib/format";
import { watch } from "../../lib/reactivity.svelte";
import type { SidecarController } from "../../state/controller";
export function installChatLifecycle(app: SidecarController) {
  watch(
    () => [app.agentPlanState.pendingHideRunId],
    () => {
      const runId = app.agentPlanState.pendingHideRunId;
      if (!runId) {
        return;
      }
      const timer = window.setTimeout(() => {
        app.setAgentPlanState((current) =>
          hideCompletedAgentPlan(current, runId),
        );
      }, AGENT_PLAN_HIDE_DELAY_MS);
      return () => window.clearTimeout(timer);
    },
  );

  watch(
    () => [app.startupProgress?.requestId],
    () => {
      if (!app.startupProgress) {
        app.setVisibleStartupRequestId(null);
        return;
      }
      const requestId = app.startupProgress.requestId;
      const timeout = window.setTimeout(() => {
        app.setVisibleStartupRequestId(requestId);
      }, 250);
      return () => window.clearTimeout(timeout);
    },
  );

  watch(
    () => [app.activeSessionId],
    () => {
      app.activeSessionIdRef.current = app.activeSessionId;
    },
  );

  watch(
    () => [app.activeSessionId],
    () => {
      if (!app.activeSessionId) {
        app.agentControlsRequestRef.current += 1;
        app.setPendingAgentInput([]);
        app.setAgentPlanState(createAgentPlanPanelState());
        return;
      }
      app.setAgentPlanState(createAgentPlanPanelState());
      void app.refreshAgentControls(app.activeSessionId!);
      const interval = window.setInterval(() => {
        void app.refreshAgentControls(app.activeSessionId!);
      }, 1000);
      return () => window.clearInterval(interval);
    },
  );
}
