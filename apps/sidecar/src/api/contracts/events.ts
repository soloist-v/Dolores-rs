export type DataEntityKind =
  | "agent_directory"
  | "agent_activity"
  | "file_changes"
  | "sessionList"
  | "session_list"
  | "session"
  | "timeline"
  | "chatItem"
  | "streamChunk"
  | "stream_chunk"
  | "toolCall"
  | "model"
  | "settings"
  | "agent_input"
  | "agent_plan"
  | "tool_runtime"
  | "tool_invocation"
  | "tool_directory"
  | "browser"
  | "installation";

export type DataChangedNotification = {
  source?: { generation: string; commitSeq: number };
  sessionId?: string | null;
  runId?: string | null;
  entityKind: DataEntityKind;
  entityId?: string | null;
  seq?: number | null;
  reason?: string | null;
};

export type AgentRunErrorNotification = {
  sessionId: string;
  error: AgentRunError;
};

export type AgentCompletionErrorNotification = AgentRunErrorNotification & {
  retryCount: number;
};

export type AgentRunError = {
  type:
    | "contextLimitExceeded"
    | "streamCancel"
    | "maxTurnsIllegal"
    | "logMessageError"
    | "addUserMessageError"
    | "addSyntheticUserMessageError"
    | "prepareError"
    | "updateLastExtDataError"
    | "completionError";
  message: string;
  estimatedTokens?: number | null;
  limitTokens?: number | null;
  origin?: string;
  detail?: string;
};
