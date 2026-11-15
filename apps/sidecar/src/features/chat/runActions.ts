import type { SidecarActions } from "../../state/actionContracts";
import type { SessionSummary } from "../../api/contracts/sessions";
import { errorMessage } from "../../lib/format";
import { clearContextRecovery } from "../../app/contextRecoveryState";
import {
  createStartupProgress,
  bindStartupSession,
  finishStartupRequest,
} from "../../app/startupProgress";

import { applyAgentPlanRefresh } from "../../app/agentPlanState";
import { api } from "../../api/operations";
import type { SidecarController } from "../../state/controller";
export function createRunActions(
  app: SidecarController,
): Pick<
  SidecarActions,
  | "beginStartupProgress"
  | "bindStartupProgressSession"
  | "endStartupProgress"
  | "refreshAgentControls"
  | "interruptActiveSession"
  | "stopSessionAgent"
  | "answerAgentInput"
  | "cancelAgentInput"
> {
  function beginStartupProgress(sessionId: string | null): number {
    app.startupRequestSequenceRef.current += 1;
    const requestId = app.startupRequestSequenceRef.current;
    app.setVisibleStartupRequestId(null);
    app.setStartupProgress(createStartupProgress(requestId, sessionId));
    return requestId;
  }

  function bindStartupProgressSession(requestId: number, sessionId: string) {
    app.setStartupProgress((current) =>
      bindStartupSession(current, requestId, sessionId),
    );
  }

  function endStartupProgress(requestId: number) {
    app.setStartupProgress((current) =>
      finishStartupRequest(current, requestId),
    );
  }

  async function refreshAgentControls(sessionId: string) {
    app.agentControlsRequestRef.current += 1;
    const requestId = app.agentControlsRequestRef.current;
    try {
      const [requests, plan] = await Promise.all([
        api.listPendingAgentInput({
          request: { sessionId },
        }),
        api.getAgentPlan({
          request: { sessionId },
        }),
      ]);
      const current = app.viewRef.current;
      if (
        requestId !== app.agentControlsRequestRef.current ||
        current.name !== "chat" ||
        current.session.id !== sessionId
      ) {
        return;
      }
      app.setPendingAgentInput(requests);
      app.setAgentPlanState((current) => applyAgentPlanRefresh(current, plan));
    } catch (caught) {
      console.warn("failed to refresh agent controls", caught);
    }
  }

  async function interruptActiveSession() {
    if (app.view.name !== "chat" || app.interruptingInput) {
      return;
    }
    app.setInterruptingInput(true);
    app.setError(null);
    try {
      await api.interruptSession({
        request: {
          sessionId: app.view.session.id,
          runId: app.agentRunSnapshots[app.view.session.id]?.runId ?? "",
        },
      });
      await app.refreshChatSession(app.view.session.id, false);
    } catch (caught) {
      app.setError(errorMessage(caught));
      await app.refreshChatSession(app.view.session.id, true);
    } finally {
      app.setInterruptingInput(false);
    }
  }

  async function stopSessionAgent(session: SessionSummary) {
    if (app.stoppingSessionId) {
      return;
    }
    app.setSessionMenu(null);
    app.setStoppingSessionId(session.id);
    app.setError(null);
    try {
      await api.stopSession({
        request: { sessionId: session.id },
      });
      app.setSessions((current) =>
        current.map((item) =>
          item.id === session.id ? { ...item, agentLiveStatus: "dead" } : item,
        ),
      );
      app.setAgentRunSnapshots((current) => {
        if (!(session.id in current)) {
          return current;
        }
        const next = { ...current };
        delete next[session.id];
        return next;
      });
      app.setContextRecoverySnapshots((current) =>
        clearContextRecovery(current, session.id),
      );
      app.setStartupProgress((current) =>
        current?.sessionId === session.id ? null : current,
      );
      if (app.streamPreviewRef.current?.sessionId === session.id) {
        app.resetStreamPreview();
      }
    } catch (caught) {
      app.setError(errorMessage(caught));
      await app.refreshSessions();
    } finally {
      app.setStoppingSessionId((current) =>
        current === session.id ? null : current,
      );
    }
  }

  async function answerAgentInput(
    requestId: string,
    answer: Record<string, string>,
  ) {
    if (!app.activeSessionId) {
      return;
    }
    app.setResolvingAgentInputId(requestId);
    app.setError(null);
    try {
      await api.answerAgentInput({
        request: { sessionId: app.activeSessionId, requestId, answer },
      });
      await app.refreshAgentControls(app.activeSessionId);
    } catch (caught) {
      app.setError(errorMessage(caught));
    } finally {
      app.setResolvingAgentInputId((current) =>
        current === requestId ? null : current,
      );
    }
  }

  async function cancelAgentInput(requestId: string) {
    if (!app.activeSessionId) {
      return;
    }
    app.setResolvingAgentInputId(requestId);
    app.setError(null);
    try {
      await api.cancelAgentInput({
        request: { sessionId: app.activeSessionId, requestId },
      });
      await app.refreshAgentControls(app.activeSessionId);
    } catch (caught) {
      app.setError(errorMessage(caught));
    } finally {
      app.setResolvingAgentInputId((current) =>
        current === requestId ? null : current,
      );
    }
  }
  return {
    beginStartupProgress,
    bindStartupProgressSession,
    endStartupProgress,
    refreshAgentControls,
    interruptActiveSession,
    stopSessionAgent,
    answerAgentInput,
    cancelAgentInput,
  };
}
