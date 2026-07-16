export type TimelineItemIdentity = {
  id: number;
  sessionId: string;
  itemSeq: number;
  kind: string;
  toolCallId?: string | null;
  metadata?: Record<string, unknown> | null;
};

/**
 * Stable identity for a rendered timeline row.
 *
 * One assistant conversation record is projected into an assistant row and
 * zero or more tool rows. Those projections intentionally share the database
 * `id`, so that id alone is not a valid React/Virtuoso key. Reusing it makes
 * the virtual list recycle an assistant Thinking card for its sibling tool
 * rows as the list changes height during streaming.
 */
export function timelineItemKey(item: TimelineItemIdentity): string {
  if (item.metadata?.streaming === true) {
    return `stream:${item.sessionId}`;
  }

  if (item.kind === "tool") {
    const toolIdentity = item.toolCallId || item.itemSeq;
    return `conversation:${item.sessionId}:${item.id}:tool:${toolIdentity}`;
  }

  return `conversation:${item.sessionId}:${item.id}:${item.kind}`;
}
