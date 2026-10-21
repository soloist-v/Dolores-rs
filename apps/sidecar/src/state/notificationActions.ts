import type { SidecarActions } from "./actionContracts";
import type { DataChangedNotification } from "../api/contracts/events";
import { shouldRefreshHomeSessions } from "../app/homeProjects";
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
      app.pendingChatRefreshRef.current = activeId;
      if (changed.entityKind === "timeline" && changed.entityId) {
        const conversationId = Number(changed.entityId);
        if (Number.isSafeInteger(conversationId)) {
          app.pendingConversationIdsRef.current.add(conversationId);
        }
      }
    }
    if (ownsSession && changed.entityKind === "session") {
      app.pendingSessionSummaryRefreshRef.current = activeId;
    }
    if (shouldRefreshHomeSessions(changed.entityKind)) {
      app.pendingSessionRefreshRef.current = true;
    }
    // No throttling: every chunk event triggers a fresh
    // `load_session_stream_preview` IPC so the renderer can read
    // whatever's currently sitting in the Rust stream cache and apply
    // it incrementally. Earlier this was throttled to 100ms with an
    // in-flight gate, which (combined with the cache.clear() that
    // runs the moment `collect_rig_stream` finishes) caused the
    // stream preview to land in one big slam instead of incrementally.
    void app.flushDataChangedRefresh();
  }

  async function flushDataChangedRefresh() {
    if (app.eventRefreshInFlightRef.current) {
      // An IPC is already in flight — let it finish; the `finally`
      // block below will run another drain if there's still pending
      // work to drain.
      return;
    }
    const chatSessionId = app.pendingChatRefreshRef.current;
    const sessionSummaryId = app.pendingSessionSummaryRefreshRef.current;
    const streamPreviewSessionId = app.pendingStreamPreviewRefreshRef.current;
    const conversationIds = new Set(app.pendingConversationIdsRef.current);
    const refreshSessionsOnly = app.pendingSessionRefreshRef.current;
    app.pendingChatRefreshRef.current = null;
    app.pendingSessionSummaryRefreshRef.current = null;
    app.pendingStreamPreviewRefreshRef.current = null;
    app.pendingConversationIdsRef.current.clear();
    app.pendingSessionRefreshRef.current = false;
    if (
      !chatSessionId &&
      !sessionSummaryId &&
      !streamPreviewSessionId &&
      !refreshSessionsOnly
    ) {
      return;
    }
    app.eventRefreshInFlightRef.current = true;
    try {
      // If the final stream chunk and its persisted conversation arrive in
      // the same batch, consume the chunk first. The authoritative DB refresh
      // then wins deterministically and a late cache pull cannot resurrect
      // the virtual timeline item it just replaced.
      if (streamPreviewSessionId) {
        await app.refreshStreamPreview(streamPreviewSessionId, true);
      }
      const tasks: Promise<unknown>[] = [];
      if (chatSessionId) {
        tasks.push(
          app.refreshChatSession(chatSessionId, true, conversationIds),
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
