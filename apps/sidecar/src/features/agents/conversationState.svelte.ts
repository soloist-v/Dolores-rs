import { api } from "../../api/operations";
import { subscribe } from "../../api/client";
import {
  DATA_CHANGED_EVENT,
  CONNECTION_RESTORED_EVENT,
} from "../../api/events";
import type { DataChangedNotification } from "../../api/contracts/events";
import type { ChatItem, ConversationSnapshot } from "../../api/contracts/chat";
import {
  mergeStreamPreviewDelta,
  type StreamPreview,
} from "../../app/streamPreviewState";
import {
  createTimelineWindowState,
  beginTimelineOpen,
  reconcileTimelineTail,
  beginTimelineOlder,
  completeTimelineOlder,
  failTimelineOlder,
  timelineRequestToken,
  selectTimelineItems,
} from "../../app/timelineWindowState";
import { watch } from "../../lib/reactivity.svelte";
import { errorMessage } from "../../lib/format";

/** A read-only cursor window. It never uses open_session, submits input or
 * changes the main chat's draft, preview cursor or navigation state. */
export function createConversationState(sessionId: () => string) {
  let window = $state(createTimelineWindowState<ChatItem>());
  let preview = $state<StreamPreview | null>(null);
  let error = $state<string | null>(null);
  let refreshCurrent = () => {};
  let snapshot: ConversationSnapshot | undefined;
  watch(
    () => sessionId(),
    () => {
      const id = sessionId();
      let disposed = false,
        inFlight = false,
        dirty = false,
        canonical = true;
      let timer: ReturnType<typeof setTimeout> | undefined;
      const stops: Array<() => void> = [];
      window = beginTimelineOpen(window, id);
      snapshot = undefined;
      preview = null;
      error = null;
      async function refresh() {
        if (disposed || !id) return;
        if (inFlight) {
          dirty = true;
          return;
        }
        inFlight = true;
        do {
          dirty = false;
          const needTail = canonical;
          canonical = false;
          try {
            const cursor = preview?.cursor ?? null;
            const frame = await api.agentConversation({
              sessionId: id,
              cursor,
              known: needTail ? undefined : snapshot,
            });
            if (disposed) return;
            if (
              frame.snapshot.sessionId !== id ||
              frame.preview.sessionId !== id
            )
              throw Error("Conversation belongs to another agent");
            const delta = frame.preview;
            // Both halves were read in one database snapshot. Publishing a new
            // canonical revision and clearing its preview is one UI update.
            if (frame.timeline) {
              const tail = frame.timeline;
              if (
                snapshot &&
                (snapshot.generation !== frame.snapshot.generation ||
                  snapshot.historyRevision !== frame.snapshot.historyRevision)
              )
                window = beginTimelineOpen(window, id);
              window = reconcileTimelineTail(
                window,
                timelineRequestToken(window)!,
                tail.items,
                tail.olderCursor,
                tail.run,
              );
            }
            snapshot = frame.snapshot;
            const merged = mergeStreamPreviewDelta(preview, delta, cursor);
            if (merged.applied) preview = merged.preview;
            else dirty = true;
            if (delta.parts.length >= 256 && delta.cursor !== cursor)
              dirty = true;
            error = null;
          } catch (caught) {
            if (!disposed) {
              error = errorMessage(caught);
              canonical = true;
            }
            // Retry only if another invalidation arrived during the failed
            // query. A failure alone never schedules a busy retry loop.
          }
        } while (dirty && !disposed);
        inFlight = false;
      }
      function invalidate(tail = true) {
        canonical ||= tail;
        if (disposed || timer) return;
        timer = setTimeout(() => {
          timer = undefined;
          void refresh();
        }, 40);
      }
      refreshCurrent = () => invalidate();
      const visible = () => {
        if (document.visibilityState === "visible") invalidate();
      };
      document.addEventListener("visibilitychange", visible);
      void (async () => {
        try {
          const stop = await subscribe<DataChangedNotification>(
            DATA_CHANGED_EVENT,
            ({ payload }) => {
              if (
                payload.sessionId === id &&
                [
                  "timeline",
                  "session",
                  "chatItem",
                  "toolCall",
                  "tool_invocation",
                  "stream_chunk",
                  "streamChunk",
                  "agent_activity",
                ].includes(payload.entityKind)
              )
                invalidate(
                  payload.entityKind !== "stream_chunk" &&
                    payload.entityKind !== "streamChunk",
                );
            },
          );
          if (disposed) {
            stop();
            return;
          }
          stops.push(stop);
          const reconnect = await subscribe(CONNECTION_RESTORED_EVENT, () =>
            invalidate(),
          );
          if (disposed) {
            reconnect();
            return;
          }
          stops.push(reconnect);
          await refresh();
        } catch (caught) {
          if (!disposed) error = errorMessage(caught);
        }
      })();
      return () => {
        disposed = true;
        if (timer) clearTimeout(timer);
        stops.forEach((stop) => stop());
        document.removeEventListener("visibilitychange", visible);
      };
    },
  );

  async function loadOlder(): Promise<ChatItem[]> {
    const next = beginTimelineOlder(window);
    window = next.state;
    const token = next.token;
    if (!token) return [];
    try {
      const page = await api.loadSessionTimelineBefore({
        sessionId: token.sessionId,
        beforeCursor: token.cursor,
      });
      window = completeTimelineOlder(
        window,
        token,
        page.items,
        page.olderCursor,
      );
      return window.sessionId === token.sessionId &&
        window.generation === token.generation
        ? page.items
        : [];
    } catch (caught) {
      window = failTimelineOlder(window, token, errorMessage(caught));
      if (errorMessage(caught).includes("resync_required")) refreshCurrent();
      return [];
    }
  }
  return {
    get timeline() {
      return selectTimelineItems(window);
    },
    get preview() {
      return preview;
    },
    get failure() {
      const resolution = window.run?.resolution;
      return resolution?.kind === "failed"
        ? {
            type: "completionError" as const,
            message: resolution.detail.message,
          }
        : null;
    },
    get error() {
      return error;
    },
    get loading() {
      return window.initialStatus === "loading" && !error;
    },
    get loadingOlder() {
      return window.olderStatus === "loading";
    },
    get hasOlder() {
      return window.olderCursor !== null;
    },
    get olderError() {
      return window.olderError;
    },
    get firstItemIndex() {
      return window.firstItemIndex;
    },
    refresh: () => refreshCurrent(),
    loadOlder,
  };
}
