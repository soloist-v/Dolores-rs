const DEFAULT_TOOL_EMOJI = "⚡";

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function toolEmojiFromMetadata(
  metadata: Record<string, unknown> | null | undefined,
  toolCallId: string | null | undefined,
): string {
  if (!toolCallId || !isRecord(metadata?.tool_calls)) {
    return DEFAULT_TOOL_EMOJI;
  }

  const toolCall = metadata.tool_calls[toolCallId];
  if (!isRecord(toolCall) || typeof toolCall.emoji !== "string") {
    return DEFAULT_TOOL_EMOJI;
  }

  return toolCall.emoji.trim() || DEFAULT_TOOL_EMOJI;
}
