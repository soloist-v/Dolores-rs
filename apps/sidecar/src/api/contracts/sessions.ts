import type { AgentRunError } from "./events";
import type { ProjectSessionPage } from "../../app/homeProjects";

export type SessionStatus =
  | "ready"
  | "running"
  | "completed"
  | "error"
  | "stopped"
  | "interrupted"
  | "shutdown"
  | "runtime_stopped"
  | "unknown";

export type AgentLiveStatus = "alive" | "dead";

export type SessionSummary = {
  id: string;
  projectId: string;
  title: string;
  workspace: string;
  updatedAt: string;
  status: SessionStatus;
  agentLiveStatus: AgentLiveStatus;
  preview: string;
  currentModelId?: string | null;
  modelAdditionalParams?: Record<string, unknown>;
  latestUsage?: Record<string, unknown> | null;
};

export type SessionPage = {
  items: SessionSummary[];
  offset: number;
  hasMore: boolean;
};

export type ChildSessionSummary = SessionSummary & {
  agentKind: string;
  currentModelId: string;
};

export type ChildSessionPage = {
  items: ChildSessionSummary[];
  offset: number;
  hasMore: boolean;
};

export type AgentInputOption = {
  label: string;
  description: string;
};

export type AgentInputQuestion = {
  id: string;
  header: string;
  question: string;
  options: AgentInputOption[];
};

export type AgentInputRequest = {
  id: string;
  session_id: string;
  run_id: string;
  tool_call_id: string;
  questions: AgentInputQuestion[];
  answer?: Record<string, string> | null;
  status: "pending" | "answered" | "canceled" | "expired" | "interrupted";
  created_at: string;
  resolved_at?: string | null;
  expires_at?: string | null;
};

export type AgentRunFailureSnapshots = Record<string, AgentRunError>;

export type ProjectSummary = {
  id: string;
  name: string;
  rootPath?: string | null;
  isDefault: boolean;
  latestSessionUpdatedAt?: string | null;
};

export type ProjectSessionState = ProjectSessionPage<SessionSummary>;

export type DeleteSessionResult = {
  deleted: boolean;
  cleanupErrors: string[];
};

export type SessionResourceKind = "mcp_server";

export type SessionManagementTab = "resources" | "childSessions";

export type SessionManagementOrigin = "sessions" | "chat";

export type SessionRuleEffect = "include" | "exclude";

export type SessionResourceRule = {
  targetId: string;
  effect: SessionRuleEffect;
};

export type SessionResourceItem = {
  id: string;
  name: string;
  details: string;
  globallyAvailable: boolean;
};
