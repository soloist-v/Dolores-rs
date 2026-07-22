export type McpState =
  | "connecting"
  | "connected"
  | "fetching_tools"
  | "fetched_tools"
  | "error";

export type McpStateNotification = {
  sessionId: string;
  serverName?: string | null;
  state: McpState;
  error?: string | null;
};

export type SessionStartNotification = {
  sessionId: string | null;
};

export type StartupPhase = "creating" | McpState;

export type StartupProgress = {
  requestId: number;
  sessionId: string | null;
  phase: StartupPhase;
  error: string | null;
  serverName?: string | null;
};

export function createStartupProgress(
  requestId: number,
  sessionId: string | null,
): StartupProgress {
  return {
    requestId,
    sessionId,
    phase: "creating",
    error: null,
  };
}

export function applySessionStart(
  current: StartupProgress | null,
  requestId: number,
  notification: SessionStartNotification,
): StartupProgress {
  if (current?.sessionId === notification.sessionId) {
    return current;
  }
  return createStartupProgress(requestId, notification.sessionId);
}

export function applyMcpState(
  current: StartupProgress | null,
  notification: McpStateNotification,
): StartupProgress | null {
  if (!current) {
    return current;
  }
  if (current.sessionId && current.sessionId !== notification.sessionId) {
    return current;
  }

  return {
    ...current,
    sessionId: notification.sessionId,
    phase: notification.state,
    ...(notification.serverName?.trim()
      ? { serverName: notification.serverName.trim() }
      : {}),
    error: notification.state === "error"
      ? notification.error?.trim() || "MCP connection failed"
      : current.error,
  };
}

export function bindStartupSession(
  current: StartupProgress | null,
  requestId: number,
  sessionId: string,
): StartupProgress | null {
  if (!current || current.requestId !== requestId) {
    return current;
  }
  return { ...current, sessionId };
}

export function finishStartupForRun(
  current: StartupProgress | null,
  sessionId: string,
): StartupProgress | null {
  if (!current) {
    return current;
  }
  // A newly-created session does not have an id in the renderer until the
  // command response arrives. The agent can emit `running` before that
  // response, especially when there are no enabled MCP servers to bind the
  // id first. With only one startup request allowed at a time, that first run
  // event is authoritative and must be allowed to dismiss the progress UI.
  if (current.sessionId && current.sessionId !== sessionId) {
    return current;
  }
  return null;
}

export function finishStartupForSession(
  current: StartupProgress | null,
  sessionId: string,
): StartupProgress | null {
  if (!current || current.sessionId !== sessionId) {
    return current;
  }
  return null;
}

export function finishStartupRequest(
  current: StartupProgress | null,
  requestId: number,
): StartupProgress | null {
  if (!current || current.requestId !== requestId) {
    return current;
  }
  return null;
}
