import type { ChatItem } from "../../api/contracts/chat";
import type { UserContentRenderPart } from "../../api/contracts/chat";
import type { UsageMetrics } from "../../api/contracts/chat";
import type { ToolCall } from "../../api/contracts/chat";
import type { SubagentInfo } from "../../api/contracts/chat";
import { optionalNumber } from "../../lib/format";
import { parseImageAttachmentMeta } from "../composer/utils";
import { isRecord } from "../../lib/format";
import { asString } from "../../lib/format";
import type { ToolIcon } from "../../app/toolPresentation";
import type { ToolOrigin } from "../../app/toolPresentation";
import { toolOriginFromMetadata } from "../../app/toolPresentation";
import { toolOriginKey } from "../../app/toolPresentation";

import { api } from "../../api/operations";

export const toolIconCache = new Map<string, Map<string, ToolIcon[]>>();

export const toolIconCacheGeneration = new Map<string, number>();

export function clearToolIconCache(sessionId: string) {
  toolIconCache.delete(sessionId);
  toolIconCacheGeneration.set(
    sessionId,
    (toolIconCacheGeneration.get(sessionId) ?? 0) + 1,
  );
}

export async function hydrateToolIcons(items: ChatItem[]): Promise<ChatItem[]> {
  const missingBySession = new Map<string, Map<string, ToolOrigin>>();
  for (const item of items) {
    if (item.kind !== "tool" || !item.sessionId) {
      continue;
    }
    const origin = toolOriginFromMetadata(item.metadata, item.toolCallId);
    const originKey = origin ? toolOriginKey(origin) : null;
    if (
      !origin ||
      !originKey ||
      toolIconCache.get(item.sessionId)?.has(originKey)
    ) {
      continue;
    }
    const origins =
      missingBySession.get(item.sessionId) ?? new Map<string, ToolOrigin>();
    origins.set(toolOriginKey(origin), origin);
    missingBySession.set(item.sessionId, origins);
  }

  await Promise.all(
    [...missingBySession].map(async ([sessionId, origins]) => {
      const generation = toolIconCacheGeneration.get(sessionId) ?? 0;
      const sessionCache =
        toolIconCache.get(sessionId) ?? new Map<string, ToolIcon[]>();
      // Reserve every requested origin before crossing the IPC boundary so
      // overlapping timeline refreshes do not issue the same query twice.
      for (const originKey of origins.keys()) {
        sessionCache.set(originKey, []);
      }
      toolIconCache.set(sessionId, sessionCache);
      try {
        const entries = await api.queryToolIcons({
          request: { sessionId, origins: [...origins.values()] },
        });
        if ((toolIconCacheGeneration.get(sessionId) ?? 0) !== generation) {
          return;
        }
        for (const entry of entries) {
          sessionCache.set(toolOriginKey(entry.origin), entry.icons);
        }
      } catch (error) {
        if ((toolIconCacheGeneration.get(sessionId) ?? 0) === generation) {
          for (const originKey of origins.keys()) {
            sessionCache.delete(originKey);
          }
          if (sessionCache.size === 0) {
            toolIconCache.delete(sessionId);
          }
        }
        console.warn("Failed to load tool icons", { sessionId, error });
      }
    }),
  );

  return items.map((item) => {
    const origin = toolOriginFromMetadata(item.metadata, item.toolCallId);
    if (!origin) {
      return item;
    }
    const icons = toolIconCache.get(item.sessionId)?.get(toolOriginKey(origin));
    return icons ? { ...item, toolIcons: icons } : item;
  });
}

export function contextRecoveryEventsFromMetadata(
  metadata: Record<string, unknown> | null | undefined,
): Array<{ sequence: number; message: string; timestamp: number }> {
  if (!Array.isArray(metadata?.events)) {
    return [];
  }
  return metadata.events.flatMap((candidate, index) => {
    if (!candidate || typeof candidate !== "object") {
      return [];
    }
    const event = candidate as Record<string, unknown>;
    if (typeof event.message !== "string" || !event.message.trim()) {
      return [];
    }
    return [
      {
        sequence: typeof event.sequence === "number" ? event.sequence : index,
        message: event.message,
        timestamp: typeof event.timestamp === "number" ? event.timestamp : 0,
      },
    ];
  });
}

export function formatContextRecoveryElapsed(milliseconds: number): string {
  const totalSeconds = Math.max(0, Math.floor(milliseconds / 1_000));
  if (totalSeconds < 60) {
    return `${totalSeconds}s`;
  }
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  return `${minutes}m ${seconds.toString().padStart(2, "0")}s`;
}

export function isRecoveryItem(item: ChatItem): boolean {
  return item.metadata?.recovery === true;
}

export function subagentInfoFromToolCall(toolCall: ToolCall): SubagentInfo {
  const metadata = toolCall.metadata ?? {};
  const result = parseJsonObject(toolCall.resultText);
  return {
    childId: asString(metadata.child_id) ?? asString(result?.child_id) ?? "",
    sessionDbPath:
      asString(metadata.session_db_path) ??
      asString(result?.session_db_path) ??
      "",
    conversationPath:
      asString(metadata.conversation_path) ??
      asString(result?.conversation_path) ??
      "",
  };
}

export const JSON_INLINE_VALUE_MAX = 60;

export const JSON_LIST_PREVIEW_MAX = 80;

export const JSON_PREVIEW_SCALAR_MAX = 24;

export const JSON_DEFAULT_EXPAND_DEPTH = 1;

export function jsonPreview(value: unknown, max: number): string {
  let text: string;
  if (Array.isArray(value)) {
    text = value.map((item) => jsonPreviewScalar(item)).join(", ");
  } else if (isRecord(value)) {
    text = Object.entries(value)
      .map(([key, child]) => `${key}: ${jsonPreviewScalar(child)}`)
      .join(", ");
  } else {
    text = jsonPreviewScalar(value);
  }
  return text.length > max ? `${text.slice(0, max)}…` : text;
}

export function jsonPreviewScalar(value: unknown): string {
  if (value === null || value === undefined) {
    return "null";
  }
  if (Array.isArray(value)) {
    return `[${value.length}]`;
  }
  if (isRecord(value)) {
    return "{…}";
  }
  if (typeof value === "string") {
    const single = value.replace(/\s+/g, " ").trim();
    return single.length > JSON_PREVIEW_SCALAR_MAX
      ? `${single.slice(0, JSON_PREVIEW_SCALAR_MAX)}…`
      : single;
  }
  return String(value);
}

export function prettyJson(value: unknown): string {
  return JSON.stringify(value, null, 2);
}

export function parseJsonObject(
  value: string | null | undefined,
): Record<string, unknown> | null {
  const parsed = parseJsonValue(value);
  return isRecord(parsed) ? parsed : null;
}

export function parseJsonValue(
  value: string | null | undefined,
): unknown | null {
  if (!value?.trim()) {
    return null;
  }
  try {
    return JSON.parse(value);
  } catch {
    return null;
  }
}

export function usageFromValue(usage: unknown): UsageMetrics | null {
  if (!usage || typeof usage !== "object" || Array.isArray(usage)) {
    return null;
  }
  const row = usage as Record<string, unknown>;
  const profile = isRecord(row.profile) ? row.profile : row;
  const inputTokens = optionalNumber(row.input_tokens);
  const outputTokens = optionalNumber(row.output_tokens);
  const reportedTotalTokens = optionalNumber(row.total_tokens);
  const cachedInputTokens = optionalNumber(row.cached_input_tokens);
  const cacheCreationInputTokens = optionalNumber(
    row.cache_creation_input_tokens,
  );
  const toolUsePromptTokens = optionalNumber(row.tool_use_prompt_tokens);
  const reasoningTokens = optionalNumber(row.reasoning_tokens);
  const reportedValues = [
    inputTokens,
    outputTokens,
    reportedTotalTokens,
    cachedInputTokens,
    cacheCreationInputTokens,
    toolUsePromptTokens,
    reasoningTokens,
  ];
  if (!reportedValues.some((value) => value != null && value !== 0)) {
    return null;
  }

  const totalTokens =
    reportedTotalTokens && reportedTotalTokens > 0
      ? reportedTotalTokens
      : (inputTokens ?? 0) + (outputTokens ?? 0);
  const maxContextTokens = optionalNumber(profile.max_context_tokens);
  const maxCompletionTokens = optionalNumber(profile.max_completion_tokens);
  const remainingContextTokens =
    maxContextTokens != null && maxContextTokens > 0
      ? Math.max(0, maxContextTokens - totalTokens)
      : undefined;
  const remainingContextPercent =
    remainingContextTokens != null && maxContextTokens != null
      ? (remainingContextTokens / maxContextTokens) * 100
      : undefined;
  const metrics: UsageMetrics = {
    inputTokens,
    outputTokens,
    totalTokens,
    cachedInputTokens,
    cacheCreationInputTokens,
    toolUsePromptTokens,
    reasoningTokens,
    maxContextTokens,
    maxCompletionTokens,
    remainingContextTokens,
    remainingContextPercent,
  };
  return metrics;
}

export function usagePercent(usage: UsageMetrics): number | null {
  if (
    usage.totalTokens != null &&
    usage.maxContextTokens != null &&
    usage.maxContextTokens > 0
  ) {
    return (usage.totalTokens / usage.maxContextTokens) * 100;
  }
  if (usage.remainingContextPercent != null) {
    return Math.max(0, 100 - usage.remainingContextPercent);
  }
  return null;
}

export function usageDetailRows(
  usage: UsageMetrics,
): Array<readonly [string, string]> {
  const percent = usagePercent(usage);
  const rows = [
    [
      "Context used",
      percent == null ? null : `${Math.round(percent * 10) / 10}%`,
    ],
    ["Input tokens", usage.inputTokens],
    ["Output tokens", usage.outputTokens],
    ["Reasoning tokens", usage.reasoningTokens],
    ["Cached input tokens", usage.cachedInputTokens],
    ["Cache creation input tokens", usage.cacheCreationInputTokens],
    ["Tool-use prompt tokens", usage.toolUsePromptTokens],
    ["Total tokens", usage.totalTokens],
    ["Max context tokens", usage.maxContextTokens],
    ["Max completion tokens", usage.maxCompletionTokens],
    ["Remaining context tokens", usage.remainingContextTokens],
    [
      "Remaining context",
      usage.remainingContextPercent == null
        ? null
        : `${Math.round(usage.remainingContextPercent * 10) / 10}%`,
    ],
  ] as const;
  return rows.flatMap(([label, value]) =>
    value == null
      ? []
      : [
          [
            label,
            typeof value === "number" ? value.toLocaleString() : value,
          ] as const,
        ],
  );
}

export function formatAgentKindLabel(value: string): string {
  switch (value) {
    case "main":
      return "Main";
    case "sub":
      return "Sub";
    case "recovery":
      return "Recovery";
    default:
      return value;
  }
}

export function toolSummaryLabel(content: string): string {
  const trimmed = content.trim();
  if (!trimmed) {
    return "Tool";
  }
  if (trimmed === "pfs") {
    return "terminal";
  }

  // Strip the synthetic `[tool call] name(args)` / `[tool call] name`
  // label the sidecar attaches to tool timeline rows so the summary
  // line shows the actual tool name (e.g. `read_file`) instead of the
  // bookkeeping prefix. Anything else is passed through unchanged.
  const stripped = trimmed.match(/^\[tool call\]\s*(.*)$/i);
  if (stripped) {
    const inner = stripped[1].trim();
    if (inner) {
      return inner.length > 80 ? `${inner.slice(0, 80)}...` : inner;
    }
  }

  return trimmed.length > 80 ? `${trimmed.slice(0, 80)}...` : trimmed;
}

export function userContentPartsFromMetadata(
  metadata: Record<string, unknown> | null | undefined,
): UserContentRenderPart[] | null {
  const input = metadata?.input;
  const values = normalizeUserContentValues(input);
  const parts = values
    .map(parseUserContentPart)
    .filter((part): part is UserContentRenderPart => part != null);

  return parts.length > 0 ? parts : null;
}

export function normalizeUserContentValues(value: unknown): unknown[] {
  if (Array.isArray(value)) {
    return value;
  }
  if (isRecord(value)) {
    const content = value.content;
    if (!asString(value.type) && Array.isArray(content)) {
      return content;
    }
    const items = value.items;
    if (!asString(value.type) && Array.isArray(items)) {
      return items;
    }
    return [value];
  }
  if (typeof value === "string" && value.trim()) {
    return [value];
  }
  return [];
}

export function parseUserContentPart(
  value: unknown,
): UserContentRenderPart | null {
  if (typeof value === "string") {
    return { kind: "text", text: value, raw: value };
  }
  if (!isRecord(value)) {
    return null;
  }

  const type = asString(value.type)?.toLowerCase();
  if (!type) {
    const text = extractTextContent(value);
    return text
      ? {
          kind: "text",
          text,
          imageMeta: parseImageAttachmentMeta(text),
          raw: value,
        }
      : null;
  }

  if (type === "text") {
    const text = extractTextContent(value);
    return text
      ? {
          kind: "text",
          text,
          imageMeta: parseImageAttachmentMeta(text),
          raw: value,
        }
      : null;
  }

  if (type === "image") {
    const mediaType = asString(value.media_type);
    const source = sourceFromDocumentData(value.data, "image", mediaType);
    return {
      kind: "image",
      src: source.src,
      label: source.label ?? mediaLabel("Image", mediaType, source.src),
      mediaType,
      raw: value,
    };
  }

  if (type === "audio") {
    const mediaType = asString(value.media_type);
    const source = sourceFromDocumentData(value.data, "audio", mediaType);
    return {
      kind: "audio",
      src: source.src,
      label: source.label ?? mediaLabel("Audio", mediaType, source.src),
      mediaType,
      raw: value,
    };
  }

  if (type === "video") {
    const mediaType = asString(value.media_type);
    const source = sourceFromDocumentData(value.data, "video", mediaType);
    return {
      kind: "video",
      src: source.src,
      label: source.label ?? mediaLabel("Video", mediaType, source.src),
      mediaType,
      raw: value,
    };
  }

  if (type === "document") {
    const mediaType = asString(value.media_type);
    const source = sourceFromDocumentData(value.data, "document", mediaType);
    return {
      kind: "document",
      src: source.src,
      text: source.text,
      label: source.label ?? mediaLabel("File", mediaType, source.src),
      mediaType,
      raw: value,
    };
  }

  if (type === "toolresult" || type === "tool_result") {
    return {
      kind: "other",
      label: "Tool result",
      text: stringifyJson(value.content ?? value),
      raw: value,
    };
  }

  return {
    kind: "other",
    label: type,
    text: stringifyJson(value),
    raw: value,
  };
}

export function extractTextContent(
  value: Record<string, unknown>,
): string | null {
  const text = asString(value.text);
  if (text != null) {
    return text;
  }

  const content = value.content;
  if (typeof content === "string") {
    return content;
  }
  if (isRecord(content)) {
    return asString(content.text) ?? null;
  }
  return null;
}

export function sourceFromDocumentData(
  data: unknown,
  kind: "image" | "audio" | "video" | "document",
  mediaType?: string,
): { src?: string; text?: string; label?: string } {
  if (typeof data === "string") {
    if (isUrlLike(data) || data.startsWith("data:")) {
      return { src: data, label: fileNameFromSource(data) };
    }
    if (kind === "document") {
      return { text: data, label: "Inline document" };
    }
    return {
      src: dataUrlForMedia(kind, mediaType, data),
      label: `Inline ${kind}`,
    };
  }

  if (!isRecord(data)) {
    return {};
  }

  const dataType = asString(data.type)?.toLowerCase();
  const value =
    asString(data.value) ?? asString(data.url) ?? asString(data.data);
  if (!value) {
    return {};
  }

  if (dataType === "url") {
    return { src: value, label: fileNameFromSource(value) };
  }
  if (dataType === "fileid" || dataType === "file_id") {
    return { label: value };
  }
  if (dataType === "base64") {
    return {
      src: dataUrlForMedia(kind, mediaType, value),
      label: `Inline ${kind}`,
    };
  }
  if (dataType === "string") {
    return kind === "document"
      ? { text: value, label: "Inline document" }
      : {
          src: dataUrlForMedia(kind, mediaType, value),
          label: `Inline ${kind}`,
        };
  }

  return { label: value };
}

export function dataUrlForMedia(
  kind: "image" | "audio" | "video" | "document",
  mediaType: string | undefined,
  base64: string,
): string {
  return `data:${mimeTypeForMedia(kind, mediaType)};base64,${base64}`;
}

export function mimeTypeForMedia(
  kind: "image" | "audio" | "video" | "document",
  mediaType: string | undefined,
): string {
  const normalized = mediaType?.trim().toLowerCase();
  if (normalized?.includes("/")) {
    return normalized;
  }
  if (!normalized) {
    if (kind === "document") {
      return "application/octet-stream";
    }
    return `${kind}/*`;
  }

  const subtype = normalized === "jpg" ? "jpeg" : normalized;
  if (kind === "document") {
    if (subtype === "pdf") {
      return "application/pdf";
    }
    if (subtype === "txt" || subtype === "text" || subtype === "plain") {
      return "text/plain";
    }
    return `application/${subtype}`;
  }
  return `${kind}/${subtype}`;
}

export function mediaLabel(
  prefix: string,
  mediaType?: string,
  src?: string,
): string {
  return (
    fileNameFromSource(src) ?? (mediaType ? `${prefix} (${mediaType})` : prefix)
  );
}

export function fileNameFromSource(
  src: string | undefined,
): string | undefined {
  if (!src) {
    return undefined;
  }
  try {
    const url = new URL(src);
    const pathname = decodeURIComponent(url.pathname.replace(/\\/g, "/"));
    const name = pathname.split("/").filter(Boolean).pop();
    return name || url.hostname || src;
  } catch {
    const normalized = src.replace(/\\/g, "/");
    return normalized.split("/").filter(Boolean).pop() || src;
  }
}

export function isUrlLike(value: string): boolean {
  return /^(https?:|file:|asset:|tauri:)/i.test(value);
}

export function stringifyJson(value: unknown): string {
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return String(value);
  }
}
