import type { AgentRunError } from "../api/contracts/events";

export const SUBAGENT_CONVERSATION_PAGE_SIZE = 50;

export const AGENT_PLAN_HIDE_DELAY_MS = 500;

export function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

export function optionalNumber(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value)
    ? value
    : undefined;
}

export function parseNonNegativeInt(value: string): number {
  const parsed = Number.parseInt(value.trim(), 10);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : 0;
}

export function parseOptionalPositiveInt(value: string): number | null {
  const parsed = Number.parseInt(value.trim(), 10);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : null;
}

export function parseOptionalNonNegativeInt(value: string): number | null {
  const trimmed = value.trim();
  if (!trimmed) {
    return null;
  }
  const parsed = Number.parseInt(trimmed, 10);
  return Number.isFinite(parsed) && parsed >= 0 ? parsed : null;
}

export function parseOptionalFloat(value: string): number | null {
  const trimmed = value.trim();
  if (!trimmed) {
    return null;
  }
  const parsed = Number.parseFloat(trimmed);
  return Number.isFinite(parsed) ? parsed : null;
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function asString(value: unknown): string | undefined {
  return typeof value === "string" ? value : undefined;
}

export function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function agentRunErrorMessage(error: AgentRunError): string {
  switch (error.type) {
    case "contextLimitExceeded": {
      const usage =
        error.estimatedTokens != null
          ? `Estimated ${error.estimatedTokens.toLocaleString()} tokens`
          : "The provider rejected the current context";
      const limit =
        error.limitTokens != null
          ? `; limit ${error.limitTokens.toLocaleString()} tokens`
          : "";
      const origin = error.origin ? ` (${error.origin})` : "";
      const detail = error.detail?.replace(/^,\s*detail=/, "").trim();
      return `Context limit exceeded${origin}. ${usage}${limit}.${detail ? `\n${detail}` : ""}`;
    }
    case "maxTurnsIllegal":
      return `Invalid agent turn limit: ${error.message}`;
    case "completionError":
      return `Model request failed: ${error.message}`;
    case "prepareError":
      return `Failed to prepare the request: ${error.message}`;
    case "logMessageError":
    case "updateLastExtDataError":
      return `Failed to save the conversation: ${error.message}`;
    case "addUserMessageError":
    case "addSyntheticUserMessageError":
      return `Failed to update the conversation context: ${error.message}`;
    case "streamCancel":
      return "";
  }
}

export function formatDateTime(value: string): string {
  if (!value.trim()) {
    return "";
  }

  const date = new Date(value);
  if (Number.isNaN(date.getTime())) {
    return value;
  }

  return new Intl.DateTimeFormat(undefined, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  }).format(date);
}
