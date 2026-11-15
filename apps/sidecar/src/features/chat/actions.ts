import type { SidecarActions } from "../../state/actionContracts";
import type { SessionSummary } from "../../api/contracts/sessions";
import { errorMessage } from "../../lib/format";
import type { ConversationSnapshot, ChatItem } from "../../api/contracts/chat";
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
import { queueTimelineRefresh } from "../../app/timelineRefresh";
import type { TimelineRefreshScope } from "../../app/timelineRefresh";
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
  let storageSnapshot: ConversationSnapshot | null = null;
  function acceptSnapshot(next: ConversationSnapshot | undefined): boolean {
    if (!next) return true;
    const previous = storageSnapshot;
    if (previous?.sessionId === next.sessionId) {
      if (
        previous.generation === next.generation &&
        (next.historyRevision < previous.historyRevision ||
          next.asOfCommit < previous.asOfCommit)
      )
        return false;
      if (
        previous.generation !== next.generation ||
        previous.historyRevision !== next.historyRevision
      ) {
        app.beginTimelineSession(next.sessionId);
      }
    }
    storageSnapshot = next;
    return true;
  }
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
    scope: TimelineRefreshScope = { kind: "tail" },
  ): Promise<boolean> {
    if (!silent) {
      app.setError(null);
    }
    let token = timelineRequestToken(app.timelineWindowRef.current);
    if (!token || token.sessionId !== sessionId) {
      token = app.beginTimelineSession(sessionId);
    }
    const requestToken = token;
    const canLoadTargetedEntries =
      scope.kind === "entries" &&
      scope.conversationIds.size > 0 &&
      app.timelineWindowRef.current.initialStatus === "ready";
    const retryTail = () => {
      app.pendingChatRefreshRef.current = queueTimelineRefresh(
        app.pendingChatRefreshRef.current,
        sessionId,
        {
          entityKind: "timeline",
          sessionId,
          source:
            storageSnapshot?.sessionId === sessionId
              ? {
                  generation: storageSnapshot.generation,
                  commitSeq: storageSnapshot.asOfCommit,
                }
              : undefined,
        },
      );
      if (app.streamPreviewRef.current?.sessionId === sessionId) {
        app.pendingStreamPreviewRefreshRef.current = sessionId;
      }
      void app.flushDataChangedRefresh();
      return false;
    };
    try {
      if (canLoadTargetedEntries && scope.kind === "entries") {
        const entries = await api.loadSessionTimelineEntries({
          request: {
            sessionId,
            conversationIds: [...scope.conversationIds],
          },
        });
        if (!app.ownsTimelineRequest(requestToken)) return false;
        if (!entries.length) return app.refreshChatSession(sessionId, true);
        if (entries[0]?.snapshot && !acceptSnapshot(entries[0].snapshot))
          return retryTail();
        if (!app.ownsTimelineRequest(requestToken)) {
          return app.refreshChatSession(sessionId, true);
        }
        const hydratedEntries: TimelineWindowEntry<ChatItem>[] = entries.map(
          (entry) => ({
            conversationId: entry.conversationId,
            items: entry.items,
          }),
        );
        app.commitTimelineWindow((current) =>
          reconcileTimelineEntries(
            current,
            requestToken,
            hydratedEntries,
            entries[0].run,
          ),
        );
        return true;
      }
      const timelinePage = await api.loadSessionTimeline({
        sessionId,
        minimum: scope.kind === "tail" ? scope.minimum : undefined,
      });
      if (!app.ownsTimelineRequest(requestToken)) return false;
      if (!acceptSnapshot(timelinePage.snapshot)) return retryTail();
      const currentToken = timelineRequestToken(app.timelineWindowRef.current)!;
      const timelineRows = timelinePage.items;
      app.commitTimelineWindow((current) =>
        reconcileTimelineTail(
          current,
          currentToken,
          timelineRows,
          timelinePage.olderCursor,
          timelinePage.run,
        ),
      );
      return true;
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
      console.warn("[timeline refresh] failed", sessionId, caught);
      return false;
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
        const rows = page.items;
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
      if (errorMessage(caught).includes("resync_required")) {
        app.beginTimelineSession(session.id);
        await app.refreshChatSession(session.id, true);
        return [];
      }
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
        request: {
          sessionId: app.view.session.id,
          startId: item.id,
          commandKey: crypto.randomUUID(),
          expectedHistoryRevision:
            storageSnapshot?.sessionId === app.view.session.id
              ? storageSnapshot.historyRevision
              : undefined,
        },
      });
      const timelineRows = page.items;
      app.commitTimelineWindow((current) =>
        replaceTimelineAfterTruncate(current, item.sessionId, timelineRows),
      );
      // Pre-populate the composer with the truncated prompt. We don't
      // reconstruct attachments across resets — the user's intent is
      // usually "tweak the wording and retry", and re-uploading is the
      // safe default.
      app.resetComposerDocument();
      app.setDraft(
        (item.content || "")
          .replaceAll("\\", "\\\\")
          .replaceAll("[[ref:", "\\[[ref:"),
      );
      if (item.metadata?.input_document)
        app.setComposerDocument(
          item.metadata
            .input_document as import("../../api/contracts/inputDocument").UserDocument,
        );
      await app.refreshChatSession(item.sessionId, true);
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
