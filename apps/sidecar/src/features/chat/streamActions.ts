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
    // Cache events can be drained before Svelte runs effects. Keep the cursor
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
      const t0 = performance.now();
      const requestGeneration = app.streamPreviewGenerationRef.current;
      // Pull the next delta after whatever cursor we last observed.
      // `streamPreview` is null when there's never been one for this
      // session, in which case the backend returns the full snapshot
      // (cursor = None → cache.get_data(None)).
      const existingCursor =
        app.streamPreviewRef.current?.sessionId === sessionId
          ? (app.streamPreviewRef.current?.cursor ?? null)
          : null;
      const delta = await api.loadSessionStreamPreview({
        sessionId,
        cursor: existingCursor,
      });
      const elapsed = Math.round(performance.now() - t0);
      // [DIAG] raw cache pull result — the most useful log when
      // diagnosing "stream preview never updates". Tells us exactly
      // what came back from the backend cache and which cursor we
      // asked for.
      console.log("[stream cache pull]", {
        elapsedMs: elapsed,
        sessionId,
        askedCursor: existingCursor,
        gotCursor: delta.cursor,
        textLen: delta.text.length,
        reasoningLen: delta.reasoning.length,
        textHead: delta.text.slice(0, 24),
      });
      const viewSnapshot = app.viewRef.current;
      const currentActive =
        viewSnapshot.name === "chat"
          ? viewSnapshot.session.id
          : app.activeSessionIdRef.current;
      if (
        currentActive !== sessionId ||
        delta.sessionId !== sessionId ||
        requestGeneration !== app.streamPreviewGenerationRef.current
      ) {
        return;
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
