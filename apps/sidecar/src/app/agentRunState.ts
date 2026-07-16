export type AgentRunState = "running" | "completed" | "failed";

export type AgentRunStateNotification = {
  sessionId: string;
  runId: string;
  state: AgentRunState;
};

export type AgentRunSnapshot = {
  runId: string;
  state: AgentRunState;
};

export type AgentRunSnapshots = Record<string, AgentRunSnapshot>;

/**
 * Applies an agent lifecycle event without allowing a delayed terminal event
 * from an older run to end the session's current run in the renderer.
 */
export function applyAgentRunState(
  current: AgentRunSnapshots,
  notification: AgentRunStateNotification,
): AgentRunSnapshots {
  const existing = current[notification.sessionId];
  const isTerminal = notification.state !== "running";
  if (isTerminal && existing && existing.runId !== notification.runId) {
    return current;
  }

  return {
    ...current,
    [notification.sessionId]: {
      runId: notification.runId,
      state: notification.state,
    },
  };
}
