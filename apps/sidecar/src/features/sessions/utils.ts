import type { SessionStatus } from "../../api/contracts/sessions";
import type { AgentLiveStatus } from "../../api/contracts/sessions";
import type { SessionSummary } from "../../api/contracts/sessions";
import { formatDateTime } from "../../lib/format";

export const DEFAULT_SESSION_PAGE_SIZE = 10;

export const RECENT_SESSION_LIMIT = 10;

export const CHILD_SESSION_PAGE_SIZE = 20;

export const statusLabels: Record<SessionStatus, string> = {
  ready: "Ready",
  running: "Running",
  completed: "Completed",
  error: "Error",
  stopped: "Stopped",
  interrupted: "Interrupted",
  shutdown: "Shutdown",
  runtime_stopped: "Runtime stopped",
  unknown: "Unknown",
};

export const statusIconClasses: Record<SessionStatus, string> = {
  ready: "text-zinc-400",
  running: "text-emerald-300",
  completed: "text-sky-300",
  error: "text-rose-300",
  stopped: "text-amber-300",
  interrupted: "text-amber-300",
  shutdown: "text-zinc-400",
  runtime_stopped: "text-zinc-400",
  unknown: "text-zinc-500",
};

export const agentLiveLabels: Record<AgentLiveStatus, string> = {
  alive: "Agent alive",
  dead: "Agent not running",
};

export const agentLiveIconClasses: Record<AgentLiveStatus, string> = {
  alive: "ring-1 ring-emerald-400/65 bg-emerald-400/5",
  dead: "",
};

export function sessionHint(session: SessionSummary): string {
  const time = formatDateTime(session.updatedAt);
  if (!time) {
    return session.workspace || "No workspace";
  }
  if (!session.workspace.trim()) {
    return time;
  }
  return `${time} · ${session.workspace}`;
}

export function normalizeStatus(status: string): SessionStatus {
  return status in statusLabels ? (status as SessionStatus) : "unknown";
}

export function normalizeAgentLiveStatus(
  status: string | null | undefined,
): AgentLiveStatus {
  return status === "alive" ? "alive" : "dead";
}
