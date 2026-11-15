export type StreamPart = { kind: "text" | "reasoning"; text: string };

export type StreamPreview = {
  source?: ConversationWatermark;
  reset?: boolean;
  sessionId: string;
  parts: StreamPart[];
  cursor: string | null;
};

export type StreamPreviewMergeResult = {
  preview: StreamPreview | null;
  applied: boolean;
};

/**
 * Applies one cache page only when it was fetched from the cursor that is
 * still current. A response based on an older cursor may overlap both the
 * rendered prefix and newer pages, so it must be rejected rather than
 * deduplicated by inspecting model text.
 */
export function mergeStreamPreviewDelta(
  existing: StreamPreview | null,
  delta: StreamPreview,
  askedCursor: string | null,
): StreamPreviewMergeResult {
  if (existing && existing.sessionId === delta.sessionId) {
    if (existing.cursor !== askedCursor) {
      return { preview: existing, applied: false };
    }
    return {
      preview: {
        sessionId: delta.sessionId,
        parts: appendParts(delta.reset ? [] : existing.parts, delta.parts),
        cursor: delta.cursor,
      },
      applied: true,
    };
  }

  // A non-null cursor belongs to a preview that has since been cleared or to
  // another session. Let a fresh request seed that state instead of reviving
  // an obsolete response.
  if (askedCursor !== null) {
    return { preview: existing, applied: false };
  }

  return {
    preview: {
      sessionId: delta.sessionId,
      parts: appendParts([], delta.parts),
      cursor: delta.cursor,
    },
    applied: true,
  };
}

function appendParts(
  previous: StreamPart[],
  incoming: StreamPart[],
): StreamPart[] {
  const parts = previous.map((part) => ({ ...part }));
  for (const part of incoming) {
    if (!part.text.length) continue;
    const last = parts.at(-1);
    if (last?.kind === part.kind) last.text += part.text;
    else parts.push({ ...part });
  }
  return parts;
}
import type { ConversationWatermark } from "../api/contracts/requests";
