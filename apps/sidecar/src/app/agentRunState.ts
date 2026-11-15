export type AgentRunState =
  | "running"
  | "stopping"
  | "finalizing"
  | "completed"
  | "interrupted"
  | "limited"
  | "failed";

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

export function isRunActive(
  durable: ConversationRun | null,
  live?: AgentRunSnapshot,
): boolean {
  if (
    live &&
    (!durable ||
      (live.runId !== durable.runId && !olderRun(live.runId, durable.runId)))
  ) {
    return activeStates.has(live.state);
  }
  return durable?.resolution === null;
}

/**
 * Applies an agent lifecycle event without allowing a delayed terminal event
 * from an older run to end the session's current run in the renderer.
 */
export function applyAgentRunState(
  current: AgentRunSnapshots,
  notification: AgentRunStateNotification,
): AgentRunSnapshots {
  const existing = current[notification.sessionId];
  if (existing && olderRun(notification.runId, existing.runId)) return current;
  if (existing?.runId === notification.runId) {
    const terminal = !["running", "stopping", "finalizing"].includes(
      existing.state,
    );
    if (
      terminal ||
      (["stopping", "finalizing"].includes(existing.state) &&
        notification.state === "running")
    )
      return current;
  }
  const introducesRun = notification.state === "running";
  if (!introducesRun && existing && existing.runId !== notification.runId) {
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
import type { ConversationRun } from "../api/contracts/chat";

const uuid7 =
  /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const activeStates = new Set(["running", "stopping", "finalizing"]);
function olderRun(left: string, right: string): boolean {
  return (
    uuid7.test(left) &&
    uuid7.test(right) &&
    left.toLowerCase() < right.toLowerCase()
  );
}
