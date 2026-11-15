import { subscribe } from "../../api/client";
import { api } from "../../api/operations";
import {
  CONNECTION_RESTORED_EVENT,
  DATA_CHANGED_EVENT,
} from "../../api/events";
import type { DataChangedNotification } from "../../api/contracts/events";
import type { RunFileChanges } from "../../api/contracts/fileChanges";

/** One subscription/query owner for the session's pinned file-change panel. */
export function createFileChangesState(
  sessionId: () => string,
  runIdsKey: () => string,
) {
  let runs = $state<Record<string, RunFileChanges>>({});
  let error = $state<string | null>(null);
  let retry = $state(0);
  let ownerSessionId: string | undefined;
  $effect(() => {
    const id = sessionId();
    const runIds = JSON.parse(runIdsKey()) as string[];
    void retry;
    let disposed = false;
    let loading = false;
    let dirty = false;
    const stops: Array<() => void> = [];
    // A new run or history page refreshes the query scope, not the session.
    // Keep the pinned cards mounted while that same-session read is in flight.
    if (ownerSessionId !== id) {
      ownerSessionId = id;
      runs = {};
    }
    error = null;
    async function refresh() {
      if (disposed) return;
      if (runIds.length === 0) return;
      if (loading) {
        dirty = true;
        return;
      }
      loading = true;
      do {
        dirty = false;
        try {
          const result = await api.fileChanges({ sessionId: id, runIds });
          if (!disposed) {
            runs = Object.fromEntries(result.map((run) => [run.runId, run]));
            error = null;
          }
        } catch (caught) {
          if (!disposed) error = String(caught);
        }
      } while (dirty && !disposed);
      loading = false;
    }
    void (async () => {
      try {
        // Subscribe before the first read; invalidations contain no file data.
        const stop = await subscribe<DataChangedNotification>(
          DATA_CHANGED_EVENT,
          ({ payload }) => {
            if (
              payload.entityKind === "file_changes" &&
              payload.sessionId === id &&
              (!payload.runId || runIds.includes(payload.runId))
            )
              void refresh();
          },
        );
        if (disposed) {
          stop();
          return;
        }
        stops.push(stop);
        const reconnect = await subscribe(
          CONNECTION_RESTORED_EVENT,
          () => void refresh(),
        );
        if (disposed) {
          reconnect();
          return;
        }
        stops.push(reconnect);
        await refresh();
      } catch (caught) {
        if (!disposed) error = String(caught);
      }
    })();
    return () => {
      disposed = true;
      stops.forEach((stop) => stop());
    };
  });
  return {
    get runs() {
      return runs;
    },
    get error() {
      return error;
    },
    refresh() {
      retry++;
    },
  };
}
