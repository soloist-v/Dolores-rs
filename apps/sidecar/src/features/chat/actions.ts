import type { SidecarActions } from "../../state/actionContracts";
import type { SessionSummary } from "../../api/contracts/sessions";
import { errorMessage } from "../../lib/format";
import { hydrateToolIcons, clearToolIconCache } from "./utils";
import type { ChatItem } from "../../api/contracts/chat";
import {
  failTimelineOpen,
  beginTimelineOpen,
  timelineRequestToken,
  resetTimelineWindow,
  beginTimelineOlder,
  reconcileTimelineEntries,
  reconcileTimelineTail,
  completeTimelineOlder,
  failTimelineOlder,
  replaceTimelineAfterTruncate,
} from "../../app/timelineWindowState";
import { api } from "../../api/operations";
import type { SidecarController } from "../../state/controller";
import type {
  TimelineRequestToken,
  TimelineOlderRequestToken,
  TimelineWindowEntry,
  TimelineWindowState,
} from "../../app/timelineWindowState";
import { finishStartupForSession } from "../../app/startupProgress";
export function createChatActions(
  app: SidecarController,
): Pick<
  SidecarActions,
  | "beginTimelineSession"
  | "ownsTimelineRequest"
  | "clearTimelineSession"
  | "beginOlderTimelineRequest"
  | "refreshChatSession"
  | "loadOlderTimeline"
  | "handleResumeSession"
  | "handleConfirmTruncate"
  | "commitTimelineWindow"
> {
  function beginTimelineSession(sessionId: string): TimelineRequestToken {
    const next = app.commitTimelineWindow((current) =>
      beginTimelineOpen(current, sessionId),
    );
    return timelineRequestToken(next)!;
  }

  function ownsTimelineRequest(token: TimelineRequestToken): boolean {
    const current = timelineRequestToken(app.timelineWindowRef.current);
    return (
      current?.sessionId === token.sessionId &&
      current.generation === token.generation
    );
  }

  function clearTimelineSession() {
    app.commitTimelineWindow(resetTimelineWindow);
  }

  function beginOlderTimelineRequest(): TimelineOlderRequestToken | null {
    const started = beginTimelineOlder(app.timelineWindowRef.current);
    if (started.state !== app.timelineWindowRef.current) {
      app.commitTimelineWindow(() => started.state);
    }
    return started.token;
  }

  async function refreshChatSession(
    sessionId: string,
    silent: boolean,
    changedConversationIds: ReadonlySet<number> = new Set(),
  ) {
    if (!silent) {
      app.setError(null);
    }
    let token = timelineRequestToken(app.timelineWindowRef.current);
    if (!token || token.sessionId !== sessionId) {
      token = app.beginTimelineSession(sessionId);
    }
    const requestToken = token;
    const canLoadTargetedEntries =
      changedConversationIds.size > 0 &&
      app.timelineWindowRef.current.initialStatus === "ready";
    const t0 = performance.now();
    try {
      if (canLoadTargetedEntries) {
        const entries = await api.loadSessionTimelineEntries({
          request: {
            sessionId,
            conversationIds: [...changedConversationIds],
          },
        });
        const hydratedEntries: TimelineWindowEntry<ChatItem>[] =
          await Promise.all(
            entries.map(async (entry) => ({
              conversationId: entry.conversationId,
              items: await hydrateToolIcons(entry.items),
            })),
          );
        app.commitTimelineWindow((current) =>
          reconcileTimelineEntries(current, requestToken, hydratedEntries),
        );
        const timelineRows = hydratedEntries.flatMap((entry) => entry.items);
        const timelineHasChangedAssistant = timelineRows.some(
          (row) =>
            row.role === "assistant" && changedConversationIds.has(row.id),
        );
        if (
          timelineHasChangedAssistant &&
          app.streamPreviewRef.current?.sessionId === sessionId &&
          app.ownsTimelineRequest(requestToken)
        ) {
          app.resetStreamPreview();
        }
        return;
      }
      const timelinePage = await api.loadSessionTimeline({
        sessionId,
      });
      const timelineRows = await hydrateToolIcons(timelinePage.items);
      const elapsed = Math.round(performance.now() - t0);
      // [DIAG] refresh result
      console.log("[refreshChat]", {
        sessionId,
        timelineRows: timelineRows.length,
        roles: timelineRows.map((row) => row.role).join(","),
        elapsedMs: elapsed,
        activeIdNow: app.activeSessionIdRef.current,
      });
      app.commitTimelineWindow((current) =>
        reconcileTimelineTail(
          current,
          requestToken,
          timelineRows,
          timelinePage.olderCursor,
        ),
      );
      // A conversation notification is emitted only after its DB write has
      // committed. Replace the virtual stream row only when that exact
      // conversation is present as an assistant row; historical assistant
      // messages must not terminate the current stream.
      const timelineHasChangedAssistant = timelineRows.some(
        (row) => row.role === "assistant" && changedConversationIds.has(row.id),
      );
      if (
        timelineHasChangedAssistant &&
        app.streamPreviewRef.current?.sessionId === sessionId &&
        app.ownsTimelineRequest(requestToken)
      ) {
        console.log("[refreshChat] replacing virtual stream item from DB", {
          conversationIds: [...changedConversationIds],
        });
        app.resetStreamPreview();
      }
    } catch (caught) {
      if (
        app.ownsTimelineRequest(requestToken) &&
        app.timelineWindowRef.current.initialStatus === "loading"
      ) {
        app.commitTimelineWindow((current) =>
          failTimelineOpen(current, requestToken, errorMessage(caught)),
        );
      }
      if (!silent && app.ownsTimelineRequest(requestToken)) {
        app.setError(errorMessage(caught));
      }
    }
  }

  async function loadOlderTimeline(session: SessionSummary) {
    let olderToken = app.beginOlderTimelineRequest();
    if (!olderToken || olderToken.sessionId !== session.id) {
      return [];
    }
    app.setError(null);
    try {
      const loadedRows: ChatItem[] = [];
      while (olderToken) {
        const requestToken = olderToken;
        const page = await api.loadSessionTimelineBefore({
          sessionId: session.id,
          beforeCursor: requestToken.cursor,
        });
        const rows = await hydrateToolIcons(page.items);
        loadedRows.unshift(...rows);
        const next = app.commitTimelineWindow((current) =>
          completeTimelineOlder(current, requestToken, rows, page.olderCursor),
        );
        if (
          rows.length > 0 ||
          next.olderCursor == null ||
          next.olderStatus === "error"
        ) {
          return loadedRows;
        }
        olderToken = app.beginOlderTimelineRequest();
      }
      return loadedRows;
    } catch (caught) {
      const failedToken = olderToken;
      let failureApplied = false;
      if (failedToken) {
        app.commitTimelineWindow((current) => {
          const next = failTimelineOlder(
            current,
            failedToken,
            errorMessage(caught),
          );
          failureApplied = next !== current;
          return next;
        });
      }
      if (failureApplied) {
        app.setError(errorMessage(caught));
      }
      return [];
    }
  }

  async function handleResumeSession() {
    if (app.view.name !== "chat") {
      return;
    }
    const sessionId = app.view.session.id;
    app.setResumingSessionId(sessionId);
    app.setError(null);
    try {
      clearToolIconCache(sessionId);
      await api.resumeSession({
        request: { sessionId },
      });
      await app.refreshChatSession(sessionId, false);
    } catch (caught) {
      app.setStartupProgress((current) =>
        finishStartupForSession(current, sessionId),
      );
      app.setError(errorMessage(caught));
      await app.refreshChatSession(sessionId, true);
    } finally {
      app.setResumingSessionId((current) =>
        current === sessionId ? null : current,
      );
    }
  }

  async function handleConfirmTruncate(item: ChatItem) {
    if (app.view.name !== "chat") {
      return;
    }
    app.setTruncating(true);
    app.setError(null);
    try {
      const page = await api.truncateConversation({
        request: { sessionId: app.view.session.id, startId: item.id },
      });
      const timelineRows = await hydrateToolIcons(page.items);
      app.commitTimelineWindow((current) =>
        replaceTimelineAfterTruncate(current, item.sessionId, timelineRows),
      );
      // Pre-populate the composer with the truncated prompt. We don't
      // reconstruct attachments across resets — the user's intent is
      // usually "tweak the wording and retry", and re-uploading is the
      // safe default.
      app.setDraft(item.content || "");
      app.setAttachments([]);
    } catch (caught) {
      app.setError(errorMessage(caught));
    } finally {
      app.setTruncating(false);
      app.setPendingTruncate(null);
    }
  }

  function commitTimelineWindow(
    update: (
      current: TimelineWindowState<ChatItem>,
    ) => TimelineWindowState<ChatItem>,
  ): TimelineWindowState<ChatItem> {
    const next = update(app.timelineWindowRef.current);
    app.timelineWindowRef.current = next;
    app.setTimelineWindowState(next);
    return next;
  }
  return {
    beginTimelineSession,
    ownsTimelineRequest,
    clearTimelineSession,
    beginOlderTimelineRequest,
    refreshChatSession,
    loadOlderTimeline,
    handleResumeSession,
    handleConfirmTruncate,
    commitTimelineWindow,
  };
}
