import type { ImageAttachmentMeta } from "./composer";
import type { ToolIcon } from "../../app/toolPresentation";

export type ChatItem = {
  id: number;
  sessionId: string;
  itemSeq: number;
  ts: string;
  kind: string;
  role?: string | null;
  content: string;
  /// Optional thinking / reasoning text produced before the assistant's
  /// final answer. Rendered as a collapsible "thinking" block in the UI so
  /// it doesn't get concatenated into the visible reply.
  reasoning?: string | null;
  status: string;
  toolCallId?: string | null;
  toolCallDbId?: number | null;
  metadata?: Record<string, unknown> | null;
  toolIcons?: ToolIcon[];
};

export type ChatPage = {
  items: ChatItem[];
  total: number;
  page: number;
  pageSize: number;
  hasMore: boolean;
};

export type ChatTimelinePage = {
  items: ChatItem[];
  olderCursor: string | null;
};

export type ChatTimelineEntry = {
  conversationId: number;
  items: ChatItem[];
};

export type UserContentRenderPart =
  | {
      kind: "text";
      text: string;
      imageMeta?: ImageAttachmentMeta;
      raw: unknown;
    }
  | {
      kind: "image";
      src?: string;
      label: string;
      mediaType?: string;
      raw: unknown;
    }
  | {
      kind: "audio";
      src?: string;
      label: string;
      mediaType?: string;
      raw: unknown;
    }
  | {
      kind: "video";
      src?: string;
      label: string;
      mediaType?: string;
      raw: unknown;
    }
  | {
      kind: "document";
      src?: string;
      label: string;
      mediaType?: string;
      text?: string;
      raw: unknown;
    }
  | { kind: "other"; label: string; text: string; raw: unknown };

export type UsageMetrics = {
  inputTokens?: number;
  outputTokens?: number;
  totalTokens?: number;
  cachedInputTokens?: number;
  cacheCreationInputTokens?: number;
  toolUsePromptTokens?: number;
  reasoningTokens?: number;
  maxContextTokens?: number;
  maxCompletionTokens?: number;
  remainingContextTokens?: number;
  remainingContextPercent?: number;
};

export type ToolCall = {
  id: number;
  sessionId: string;
  runId: string;
  itemId: number;
  toolCallId: string;
  turn?: number | null;
  toolName: string;
  args: unknown;
  metadata: Record<string, unknown>;
  resultText?: string | null;
  status: string;
  startedAt: string;
  finishedAt?: string | null;
};

export type SubagentInfo = {
  childId: string;
  sessionDbPath: string;
  conversationPath: string;
};

export type TimelineHistoryContext = {
  hasOlder: boolean;
  loadingOlder: boolean;
  olderError: string | null;
  onRetry: () => void;
};
