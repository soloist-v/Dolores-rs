import type { SidecarActions } from "../../state/actionContracts";
import type { StreamPreview } from "../../app/streamPreviewState";
import { errorMessage } from "../../lib/format";
import { mergeStreamPreviewDelta } from "../../app/streamPreviewState";
import { api } from "../../api/operations";
import type { SidecarController } from "../../state/controller";
export function createStreamActions(
  app: SidecarController,
): Pick<
  SidecarActions,
  "commitStreamPreview" | "resetStreamPreview" | "refreshStreamPreview"
> {
  function commitStreamPreview(next: StreamPreview | null) {
    // Events can be drained before Svelte runs effects. Keep the cursor
    // mirror current synchronously so the next request cannot reuse a page.
    app.streamPreviewRef.current = next;
    app.setStreamPreview(next);
  }

  function resetStreamPreview() {
    // Prevent an in-flight response from reviving a finalized or old turn.
    app.streamPreviewGenerationRef.current += 1;
    app.commitStreamPreview(null);
  }

  async function refreshStreamPreview(sessionId: string, silent: boolean) {
    try {
      const requestGeneration = app.streamPreviewGenerationRef.current;
      // Cursors identify one durable model Work, not a text offset shared
      // across turns. A reset may mean either settlement or a different Work.
      const existingCursor =
        app.streamPreviewRef.current?.sessionId === sessionId
          ? (app.streamPreviewRef.current?.cursor ?? null)
          : null;
      const delta = await api.loadSessionStreamPreview({
        sessionId,
        cursor: existingCursor,
      });
      const ownsRequest = () => {
        const view = app.viewRef.current;
        const activeId =
          view.name === "chat"
            ? view.session.id
            : app.activeSessionIdRef.current;
        return (
          activeId === sessionId &&
          delta.sessionId === sessionId &&
          requestGeneration === app.streamPreviewGenerationRef.current
        );
      };
      if (!ownsRequest()) return;

      // SQLite deletes a Work's deltas in the same transaction that records
      // its message. Keep the rendered preview until the canonical query has
      // reached that transaction; an empty reset alone is not a UI handoff.
      if (delta.reset && existingCursor !== null) {
        const loaded = await app.refreshChatSession(sessionId, true, {
          kind: "tail",
          minimum: delta.source,
        });
        if (!loaded || !ownsRequest()) return;
      }
      const merged = mergeStreamPreviewDelta(
        app.streamPreviewRef.current,
        delta,
        existingCursor,
      );
      if (!merged.applied) {
        console.log("[stream cache pull] ignored stale cursor", {
          sessionId,
          askedCursor: existingCursor,
          currentCursor: app.streamPreviewRef.current?.cursor ?? null,
          gotCursor: delta.cursor,
        });
        // The stale response may also contain chunks newer than the page that
        // won the race. Re-read from the current cursor instead of trying to
        // infer the overlap from text. The event drain's finally block will
        // pick this up after the current request releases its in-flight gate.
        app.pendingStreamPreviewRefreshRef.current = sessionId;
        return;
      }
      app.commitStreamPreview(merged.preview);
    } catch (caught) {
      console.error("[stream cache pull] FAILED", caught);
      if (!silent) {
        app.setError(errorMessage(caught));
      }
    }
  }
  return { commitStreamPreview, resetStreamPreview, refreshStreamPreview };
}
