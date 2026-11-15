import type { SidecarActions } from "./actionContracts";
import type { DataChangedNotification } from "../api/contracts/events";
import { shouldRefreshHomeSessions } from "../app/homeProjects";
import { queueTimelineRefresh } from "../app/timelineRefresh";
import type { SidecarController } from "./controller";
export function createNotificationActions(
  app: SidecarController,
): Pick<
  SidecarActions,
  "scheduleDataChangedRefresh" | "flushDataChangedRefresh"
> {
  function scheduleDataChangedRefresh(changed: DataChangedNotification) {
    // Read the active session id from the `viewRef` mirror (synchronously
    // updated by a the view effect), not from `activeSessionIdRef`,
    // because service notifications can arrive on the same tick the
    // `setView({ name: "chat", ... })` commit landed — i.e. before
    // the active session effect has had a chance to fire — and we
    // would otherwise treat every stream-chunk notification as
    // belonging to "no session" and drop it.
    const viewSnapshot = app.viewRef.current;
    const activeId =
      viewSnapshot.name === "chat" ? viewSnapshot.session.id : null;
    // Broadcast notifications may belong to another client's active session.
    const ownsSession =
      activeId != null &&
      (!changed.sessionId || changed.sessionId === activeId);
    if (
      ownsSession &&
      (changed.entityKind === "streamChunk" ||
        changed.entityKind === "stream_chunk")
    ) {
      app.pendingStreamPreviewRefreshRef.current = activeId;
    }
    if (
      ownsSession &&
      [
        "session",
        "timeline",
        "chatItem",
        "toolCall",
        "tool_invocation",
      ].includes(changed.entityKind)
    ) {
      app.pendingChatRefreshRef.current = queueTimelineRefresh(
        app.pendingChatRefreshRef.current,
        activeId,
        changed,
      );
    }
    if (ownsSession && changed.entityKind === "session") {
      app.pendingSessionSummaryRefreshRef.current = activeId;
    }
    if (shouldRefreshHomeSessions(changed.entityKind)) {
      app.pendingSessionRefreshRef.current = true;
    }
    // Drain immediately. Notifications arriving during a query are coalesced
    // into the next drain without losing a broader invalidation scope.
    void app.flushDataChangedRefresh();
  }

  async function flushDataChangedRefresh() {
    if (app.eventRefreshInFlightRef.current) {
      // An IPC is already in flight — let it finish; the `finally`
      // block below will run another drain if there's still pending
      // work to drain.
      return;
    }
    const chatRefresh = app.pendingChatRefreshRef.current;
    const sessionSummaryId = app.pendingSessionSummaryRefreshRef.current;
    const streamPreviewSessionId = app.pendingStreamPreviewRefreshRef.current;
    const refreshSessionsOnly = app.pendingSessionRefreshRef.current;
    app.pendingChatRefreshRef.current = null;
    app.pendingSessionSummaryRefreshRef.current = null;
    app.pendingStreamPreviewRefreshRef.current = null;
    app.pendingSessionRefreshRef.current = false;
    if (
      !chatRefresh &&
      !sessionSummaryId &&
      !streamPreviewSessionId &&
      !refreshSessionsOnly
    ) {
      return;
    }
    app.eventRefreshInFlightRef.current = true;
    try {
      // A preview reset first loads the canonical timeline through the same
      // storage watermark, so removing a sealed Work cannot hide its reply.
      if (streamPreviewSessionId) {
        await app.refreshStreamPreview(streamPreviewSessionId, true);
      }
      const tasks: Promise<unknown>[] = [];
      if (chatRefresh) {
        tasks.push(
          app.refreshChatSession(
            chatRefresh.sessionId,
            true,
            chatRefresh.scope,
          ),
        );
      }
      if (sessionSummaryId) {
        tasks.push(app.refreshActiveSessionSummary(sessionSummaryId, true));
      }
      if (refreshSessionsOnly) {
        tasks.push(app.refreshSessions());
      }
      if (tasks.length === 0) {
        return;
      }
      await Promise.all(tasks);
    } finally {
      app.eventRefreshInFlightRef.current = false;
      // Drain any pending events that landed while we were awaiting.
      if (
        app.pendingChatRefreshRef.current ||
        app.pendingSessionSummaryRefreshRef.current ||
        app.pendingStreamPreviewRefreshRef.current ||
        app.pendingSessionRefreshRef.current
      ) {
        void app.flushDataChangedRefresh();
      }
    }
  }
  return { scheduleDataChangedRefresh, flushDataChangedRefresh };
}
