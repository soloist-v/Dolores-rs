import { onMount } from "svelte";
import { api } from "../../api/operations";
import { subscribe } from "../../api/client";
import {
  DATA_CHANGED_EVENT,
  CONNECTION_RESTORED_EVENT,
} from "../../api/events";
import type { DataChangedNotification } from "../../api/contracts/events";
import type { AgentOverview } from "../../api/contracts/agents";
import { watch } from "../../lib/reactivity.svelte";
import { errorMessage } from "../../lib/format";

/** One subscription/query owner supplies both the titlebar badge and overview. */
export function createAgentOverviewState(enabled = true) {
  let data = $state<AgentOverview | null>(null);
  let error = $state<string | null>(null);
  let loading = $state(false);
  let query = $state("");
  let activeOnly = $state(false);
  let offset = $state(0);
  let selectedId = $state<string | null>(null);
  let ready = false,
    disposed = false,
    dirty = false,
    inFlight = false,
    version = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;

  async function refresh() {
    if (!ready || disposed) return;
    if (inFlight) {
      dirty = true;
      return;
    }
    inFlight = true;
    loading = true;
    do {
      dirty = false;
      const token = version;
      try {
        const next = await api.agentOverview({
          offset,
          limit: 20,
          query,
          activeOnly,
          selectedAgentId: selectedId,
        });
        if (!disposed && token === version) {
          // Deletions can remove the last page while it is open.
          if (offset > 0 && !next.groups.length) {
            offset = Math.max(0, Math.floor((next.totalGroups - 1) / 20) * 20);
          } else {
            data = next;
            error = null;
          }
        }
      } catch (caught) {
        if (!disposed && token === version) error = errorMessage(caught);
      }
    } while (dirty && !disposed);
    inFlight = false;
    loading = false;
  }
  function invalidate() {
    if (disposed || timer) return;
    timer = setTimeout(() => {
      timer = undefined;
      void refresh();
    }, 80);
  }
  watch(
    () => [query, activeOnly, offset, selectedId],
    () => {
      version++;
      void refresh();
    },
  );
  onMount(() => {
    if (!enabled) return;
    const stops: Array<() => void> = [];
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
              [
                "agent_activity",
                "agent_directory",
                "session",
                "session_list",
                "sessionList",
                "timeline",
              ].includes(payload.entityKind)
            )
              invalidate();
          },
        );
        if (disposed) {
          stop();
          return;
        }
        stops.push(stop);
        const reconnect = await subscribe(
          CONNECTION_RESTORED_EVENT,
          invalidate,
        );
        if (disposed) {
          reconnect();
          return;
        }
        stops.push(reconnect);
        ready = true;
        await refresh();
      } catch (caught) {
        if (!disposed) error = errorMessage(caught);
      }
    })();
    return () => {
      disposed = true;
      version++;
      if (timer) clearTimeout(timer);
      stops.forEach((stop) => stop());
      document.removeEventListener("visibilitychange", visible);
    };
  });
  return {
    get data() {
      return data;
    },
    get error() {
      return error;
    },
    get loading() {
      return loading;
    },
    get query() {
      return query;
    },
    set query(value: string) {
      offset = 0;
      query = value;
    },
    get activeOnly() {
      return activeOnly;
    },
    set activeOnly(value: boolean) {
      offset = 0;
      activeOnly = value;
    },
    get offset() {
      return offset;
    },
    set offset(value: number) {
      offset = Math.max(0, value);
    },
    get selectedId() {
      return selectedId;
    },
    set selectedId(value: string | null) {
      selectedId = value;
    },
    get activeCount() {
      return (data?.counts.running ?? 0) + (data?.counts.waiting ?? 0);
    },
    refresh,
  };
}
export type AgentOverviewState = ReturnType<typeof createAgentOverviewState>;
