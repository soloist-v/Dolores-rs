import type { ApiEvent, SidecarTransport, Unsubscribe } from "../client";
import {
  CONNECTION_RESTORED_EVENT,
  DATA_CHANGED_EVENT,
  AGENT_RUN_STATE_EVENT,
} from "../events.ts";

type Invalidation = {
  type: "ready" | "changed" | "resync" | "heartbeat";
  epoch?: string;
  seq?: number;
  topic?: string;
  key?: string;
  metadata?: unknown;
};
type Handler = (event: ApiEvent<unknown>) => void;

/** HTTP carries data; one shared WebSocket broadcasts resource invalidations. */
export function createHttpTransport(baseUrl: string): SidecarTransport {
  const base = baseUrl.replace(/\/$/, "");
  const subscribers = new Map<string, Set<Handler>>();
  const versions = new Map<string, number>();
  const pending = new Map<string, Promise<void>>();
  let socket: WebSocket | undefined;
  let reconnectTimer: ReturnType<typeof setTimeout> | undefined;
  let reconnectAttempt = 0;
  let opened = false;
  let active = false;
  let epoch: string | undefined;
  let sequence = 0;
  let revision = 0;
  let resolveReady: (() => void) | undefined;
  let ready: Promise<void>;
  const resetReady = () => {
    ready = new Promise<void>((resolve) => {
      resolveReady = resolve;
    });
  };
  resetReady();

  function dispatch(topic: string, payload: unknown) {
    for (const handler of subscribers.get(topic) ?? [])
      handler({ payload, authoritative: true });
  }
  async function query<T>(
    operation: string,
    parameters?: Record<string, unknown>,
  ): Promise<T> {
    const response = await fetch(
      `${base}/api/${encodeURIComponent(operation)}`,
      {
        method: "POST",
        credentials: "include",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(parameters ?? {}),
      },
    );
    if (!response.ok)
      throw new Error((await response.text()) || `HTTP ${response.status}`);
    if (response.status === 204) return undefined as T;
    return response.json() as Promise<T>;
  }
  function refreshAll() {
    dispatch(CONNECTION_RESTORED_EVENT, undefined);
  }
  async function hydrate(connection: WebSocket): Promise<void> {
    const startedRevision = revision;
    const snapshots =
      await query<
        { topic: string; key: string; seq: number; payload: unknown }[]
      >("event_states");
    if (socket !== connection) return;
    if (startedRevision !== revision) return hydrate(connection);
    for (const snapshot of snapshots) {
      const key = `${snapshot.topic}:${snapshot.key}`;
      if ((versions.get(key) ?? 0) > snapshot.seq) continue;
      versions.set(key, snapshot.seq);
      dispatch(snapshot.topic, snapshot.payload);
    }
  }
  function invalidate(event: Invalidation, connection: WebSocket) {
    if (!event.topic || !event.key) return;
    const { topic, key } = event;
    if (topic === DATA_CHANGED_EVENT) {
      dispatch(topic, event.metadata);
      return;
    }
    const resource = `${topic}:${key}`;
    versions.set(resource, event.seq ?? 0);
    if (pending.has(resource)) return;
    const task = (async () => {
      do {
        const version = versions.get(resource);
        const startedRevision = revision;
        const payload = await query<unknown>("event_state", { topic, key });
        if (socket !== connection) return;
        if (versions.get(resource) !== version || startedRevision !== revision)
          continue;
        if (payload != null) dispatch(topic, payload);
        return;
      } while (socket === connection);
    })()
      .catch((error) => {
        console.warn("Event state refresh failed", error);
        connection.close();
      })
      .finally(() => {
        if (pending.get(resource) === task) pending.delete(resource);
      });
    pending.set(resource, task);
  }
  function connect() {
    if (socket || !active) return;
    const url = new URL(
      `${base}/api/events`,
      globalThis.location?.href ?? "http://localhost",
    );
    url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
    const connection = new WebSocket(url);
    socket = connection;
    connection.onmessage = (message) => {
      if (socket !== connection) return;
      let event: Invalidation;
      try {
        event = JSON.parse(String(message.data));
      } catch {
        return;
      }
      if (event.type === "ready") {
        revision++;
        if (epoch !== event.epoch) {
          versions.clear();
          pending.clear();
        }
        epoch = event.epoch;
        sequence = event.seq ?? 0;
        reconnectAttempt = 0;
        // Server has registered its broadcast receiver before sending ready.
        resolveReady?.();
        resolveReady = undefined;
        void hydrate(connection).catch((error) => {
          console.warn("Runtime state sync failed", error);
          connection.close();
        });
        if (opened) refreshAll();
        opened = true;
      } else if (event.type === "resync") {
        revision++;
        refreshAll();
        void hydrate(connection).catch(() => connection.close());
      } else if (event.type === "changed") {
        // A run transition can clear error/startup/recovery state from other topics.
        if (event.topic === AGENT_RUN_STATE_EVENT) revision++;
        if (event.seq && event.seq > sequence + 1) refreshAll();
        sequence = Math.max(sequence, event.seq ?? 0);
        invalidate(event, connection);
      }
    };
    connection.onclose = () => {
      if (socket !== connection) return;
      socket = undefined;
      if (!resolveReady) resetReady();
      pending.clear();
      if (active)
        reconnectTimer = setTimeout(
          connect,
          Math.min(500 * 2 ** reconnectAttempt++, 10000),
        );
    };
    connection.onerror = () => connection.close();
  }
  function start() {
    if (!active && typeof document !== "undefined")
      document.addEventListener("visibilitychange", onVisible);
    active = true;
    connect();
  }
  const onVisible = () => {
    if (!active || document.visibilityState !== "visible") return;
    // Suspended mobile sockets may appear open even though the TCP connection is gone.
    if (socket) {
      const stale = socket;
      socket = undefined;
      if (!resolveReady) resetReady();
      stale.close();
    }
    if (reconnectTimer) clearTimeout(reconnectTimer);
    connect();
  };
  return {
    resourceUrl: (path: string) => `${base}${path}`,
    async request<T>(
      operation: string,
      parameters?: Record<string, unknown>,
    ): Promise<T> {
      start();
      const readOnly =
        /^(list_|load_|get_|query_|detect_|normalize_|event_state)/.test(
          operation,
        );
      for (;;) {
        await ready!;
        const connection = socket,
          startedRevision = revision;
        const result = await query<T>(operation, parameters);
        if (
          !readOnly ||
          (connection === socket && startedRevision === revision)
        )
          return result;
      }
    },
    async subscribe<T>(
      topic: string,
      handler: (event: ApiEvent<T>) => void,
    ): Promise<Unsubscribe> {
      let handlers = subscribers.get(topic);
      if (!handlers) subscribers.set(topic, (handlers = new Set()));
      handlers.add(handler as Handler);
      start();
      let disposed = false;
      return () => {
        if (disposed) return;
        disposed = true;
        handlers!.delete(handler as Handler);
        if (!handlers!.size) subscribers.delete(topic);
        if (!subscribers.size) {
          active = false;
          if (typeof document !== "undefined")
            document.removeEventListener("visibilitychange", onVisible);
          if (reconnectTimer) clearTimeout(reconnectTimer);
          const connection = socket;
          socket = undefined;
          connection?.close();
          resetReady();
          opened = false;
        }
      };
    },
  };
}
