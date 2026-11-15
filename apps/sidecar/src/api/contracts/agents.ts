export type AgentSummary = {
  id: string;
  parent_id: string | null;
  title: string;
  task: {
    origin: string;
    message_id: string;
    summary: string;
    truncated: boolean;
  } | null;
  lifecycle: "opening" | "open" | "closing" | "closed";
  activity: string;
  current_run_id: string | null;
  can_send: boolean;
  can_wait: boolean;
  can_close: boolean;
};
export type AgentDirectory = {
  scope_id: string;
  self_id: string;
  revision: number;
  agents: AgentSummary[];
  next_cursor: string | null;
};
export type AgentDelivery = {
  scopeId: string;
  messageId: string;
  targetAgentId?: string;
  status: "prepared" | "settled";
  receipt?: import("./agent").InputReceipt | null;
  error?: string | null;
};

export type AgentOverviewEntry = {
  agent: AgentSummary;
  lastRun: import("./chat").ConversationRun | null;
  available: boolean;
  error: string | null;
  updatedAt: string;
};
export type AgentOverviewGroup = {
  sessionId: string;
  title: string;
  agents: AgentOverviewEntry[];
};
export type AgentOverview = {
  groups: AgentOverviewGroup[];
  counts: {
    total: number;
    running: number;
    waiting: number;
    idle: number;
    closed: number;
  };
  totalGroups: number;
  offset: number;
  hasMore: boolean;
  selected: AgentOverviewEntry | null;
};
export type AgentOverviewRequest = {
  offset: number;
  limit: number;
  query: string;
  activeOnly: boolean;
  selectedAgentId: string | null;
};
