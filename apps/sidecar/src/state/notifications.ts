import { api } from "../api/operations";
import { CONNECTION_RESTORED_EVENT } from "../api/events";
import { isBubbleWindow, sessionWindowId } from "../platform/windows";
import type {
  DataChangedNotification,
  AgentRunErrorNotification,
  AgentCompletionErrorNotification,
} from "../api/contracts/events";
import { agentRunErrorMessage } from "../lib/format";
import {
  DATA_CHANGED_EVENT,
  AGENT_RUN_ERROR_EVENT,
  AGENT_COMPLETION_ERROR_EVENT,
  AGENT_RUN_STATE_EVENT,
  MCP_STATE_EVENT,
  SESSION_START_EVENT,
  CONTEXT_RECOVERY_EVENT,
} from "../api/events";
import type { AgentRunStateNotification } from "../app/agentRunState";
import { applyAgentRunState } from "../app/agentRunState";
import { applyAgentPlanRunState } from "../app/agentPlanState";
import {
  finishStartupForRun,
  applyMcpState,
  applySessionStart,
} from "../app/startupProgress";
import {
  clearContextRecovery,
  applyContextRecoveryState,
} from "../app/contextRecoveryState";
import type {
  McpStateNotification,
  SessionStartNotification,
} from "../app/startupProgress";
import type { ContextRecoveryNotification } from "../app/contextRecoveryState";
import { onMount } from "svelte";
import { subscribe } from "../api/client";
import type { SidecarController } from "./controller";
export function installNotifications(app: SidecarController) {
  onMount(() => {
    const refresh = () => {
      void api.loadSettingsOverview().then(app.setSettings).catch(console.warn);
      app.homeSessionRefresh.invalidate();
      void app.refreshSessions();
      const sessionId = app.activeSessionId;
      if (sessionId) {
        app.commitTimelineWindow((current) => ({
          ...current,
          generation: current.generation + 1,
          olderStatus: "idle",
        }));
        // Reject pre-reconnect responses while retaining the visible preview
        // until the canonical timeline acknowledges the sealed Work.
        app.streamPreviewGenerationRef.current += 1;
        void app
          .refreshStreamPreview(sessionId, true)
          .then(() => app.refreshChatSession(sessionId, true));
        void app.refreshAgentControls(sessionId);
      }
    };
    const onVisible = () => {
      if (document.visibilityState === "visible") refresh();
    };
    document.addEventListener("visibilitychange", onVisible);
    const subscription = subscribe(CONNECTION_RESTORED_EVENT, refresh);
    return () => {
      document.removeEventListener("visibilitychange", onVisible);
      void subscription.then((dispose) => dispose());
    };
  });

  onMount(() => {
    if (isBubbleWindow) {
      return;
    }
    let disposed = false;
    const unlistenDataChanged = subscribe<DataChangedNotification>(
      DATA_CHANGED_EVENT,
      (event) => {
        if (disposed) {
          return;
        }
        const changed = event.payload;
        if (
          sessionWindowId &&
          changed.sessionId &&
          changed.sessionId !== sessionWindowId
        ) {
          return;
        }
        if (changed.entityKind === "settings") {
          void api
            .loadSettingsOverview()
            .then(app.setSettings)
            .catch(console.warn);
        }
        app.scheduleDataChangedRefresh(changed);
        if (
          (changed.entityKind === "agent_input" ||
            changed.entityKind === "agent_plan") &&
          changed.sessionId &&
          app.viewRef.current.name === "chat" &&
          app.viewRef.current.session.id === changed.sessionId
        ) {
          void app.refreshAgentControls(changed.sessionId);
        }
        const viewSnapshot = app.viewRef.current;
        const refreshChildView =
          changed.entityKind !== "browser" &&
          ((viewSnapshot.name === "childTimeline" &&
            changed.sessionId === viewSnapshot.child.id &&
            changed.entityKind !== "streamChunk" &&
            changed.entityKind !== "stream_chunk") ||
            (viewSnapshot.name === "sessionManagement" &&
              changed.entityKind !== "streamChunk" &&
              changed.entityKind !== "stream_chunk"));
        if (refreshChildView) {
          app.setSessionViewRefreshKey((current) => current + 1);
        }
      },
    );
    const unlistenAgentRunError = subscribe<AgentRunErrorNotification>(
      AGENT_RUN_ERROR_EVENT,
      (event) => {
        if (disposed) {
          return;
        }
        const notification = event.payload;
        if (sessionWindowId && notification.sessionId !== sessionWindowId) {
          return;
        }
        app.scheduleDataChangedRefresh({
          sessionId: notification.sessionId,
          entityKind: "session",
          entityId: notification.sessionId,
        });
        if (notification.error.type === "streamCancel") {
          return;
        }
        app.setAgentRunFailures((current) => ({
          ...current,
          [notification.sessionId]: notification.error,
        }));
        app.setError(agentRunErrorMessage(notification.error));
      },
    );
    const unlistenAgentCompletionError =
      subscribe<AgentCompletionErrorNotification>(
        AGENT_COMPLETION_ERROR_EVENT,
        (event) => {
          if (disposed) {
            return;
          }
          const notification = event.payload;
          if (sessionWindowId && notification.sessionId !== sessionWindowId) {
            return;
          }
          app.setError(
            `Model request failed. Retrying (${notification.retryCount}): ${notification.error.message}`,
          );
        },
      );
    const unlistenAgentRunState = subscribe<AgentRunStateNotification>(
      AGENT_RUN_STATE_EVENT,
      (event) => {
        if (disposed) {
          return;
        }
        const notification = event.payload;
        if (sessionWindowId && notification.sessionId !== sessionWindowId) {
          return;
        }
        app.setAgentRunSnapshots((current) =>
          event.authoritative
            ? {
                ...current,
                [notification.sessionId]: {
                  runId: notification.runId,
                  state: notification.state,
                },
              }
            : applyAgentRunState(current, notification),
        );
        const currentView = app.viewRef.current;
        if (
          currentView.name === "chat" &&
          currentView.session.id === notification.sessionId
        ) {
          app.setAgentPlanState((current) =>
            applyAgentPlanRunState(
              current,
              notification.runId,
              notification.state,
            ),
          );
        }
        if (event.authoritative || notification.state === "running") {
          app.setStartupProgress((current) =>
            finishStartupForRun(current, notification.sessionId),
          );
        }
        if (
          notification.state === "running" ||
          (event.authoritative && notification.state === "completed")
        ) {
          app.setAgentRunFailures((current) => {
            if (!(notification.sessionId in current)) {
              return current;
            }
            const next = { ...current };
            delete next[notification.sessionId];
            return next;
          });
          app.setStartupProgress((current) =>
            finishStartupForRun(current, notification.sessionId),
          );
        }
        if (notification.state !== "running") {
          app.setContextRecoverySnapshots((current) =>
            clearContextRecovery(current, notification.sessionId),
          );
          app.scheduleDataChangedRefresh({
            sessionId: notification.sessionId,
            entityKind: "session",
            entityId: notification.sessionId,
          });
        }
      },
    );
    const unlistenMcpState = subscribe<McpStateNotification>(
      MCP_STATE_EVENT,
      (event) => {
        if (disposed) {
          return;
        }
        if (sessionWindowId && event.payload.sessionId !== sessionWindowId) {
          return;
        }
        app.setStartupProgress((current) =>
          applyMcpState(current, event.payload),
        );
      },
    );
    const unlistenSessionStart = subscribe<SessionStartNotification>(
      SESSION_START_EVENT,
      (event) => {
        if (disposed) {
          return;
        }
        const notification = event.payload;
        if (notification.sessionId) {
          const viewSnapshot = app.viewRef.current;
          if (
            viewSnapshot.name !== "chat" ||
            viewSnapshot.session.id !== notification.sessionId
          ) {
            return;
          }
        } else if (!app.submittingInputRef.current) {
          // A newly-created session has no id until Core finishes creating
          // it. Only attach this global notification to the local submit
          // operation that initiated the creation.
          return;
        }
        app.startupRequestSequenceRef.current += 1;
        const requestId = app.startupRequestSequenceRef.current;
        app.setStartupProgress((current) =>
          applySessionStart(current, requestId, notification),
        );
      },
    );
    const unlistenContextRecovery = subscribe<ContextRecoveryNotification>(
      CONTEXT_RECOVERY_EVENT,
      (event) => {
        if (disposed) {
          return;
        }
        if (sessionWindowId && event.payload.sessionId !== sessionWindowId) {
          return;
        }
        app.setContextRecoverySnapshots((current) =>
          applyContextRecoveryState(
            event.authoritative &&
              event.payload.state === "progress" &&
              !current[event.payload.sessionId]
              ? applyContextRecoveryState(current, {
                  sessionId: event.payload.sessionId,
                  state: "start",
                })
              : current,
            event.payload,
          ),
        );
      },
    );
    return () => {
      disposed = true;
      if (app.eventRefreshTimerRef.current != null) {
        window.clearTimeout(app.eventRefreshTimerRef.current);
        app.eventRefreshTimerRef.current = null;
      }
      unlistenDataChanged.then((dispose) => dispose()).catch(() => {});
      unlistenAgentRunError.then((dispose) => dispose()).catch(() => {});
      unlistenAgentCompletionError.then((dispose) => dispose()).catch(() => {});
      unlistenAgentRunState.then((dispose) => dispose()).catch(() => {});
      unlistenMcpState.then((dispose) => dispose()).catch(() => {});
      unlistenSessionStart.then((dispose) => dispose()).catch(() => {});
      unlistenContextRecovery.then((dispose) => dispose()).catch(() => {});
    };
  });
}
