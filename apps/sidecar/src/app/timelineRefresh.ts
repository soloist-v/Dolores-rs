import type { DataChangedNotification } from "../api/contracts/events";
import type { ConversationWatermark } from "../api/contracts/requests";

export type TimelineRefreshScope =
  | { kind: "tail"; minimum?: ConversationWatermark }
  | { kind: "entries"; conversationIds: ReadonlySet<number> };

export type TimelineRefresh = {
  sessionId: string;
  scope: TimelineRefreshScope;
};

/** A session invalidation must never be narrowed to a list of message IDs. */
export function queueTimelineRefresh(
  pending: TimelineRefresh | null,
  sessionId: string,
  changed: DataChangedNotification,
): TimelineRefresh {
  const id =
    changed.entityKind === "timeline" && changed.entityId
      ? Number(changed.entityId)
      : NaN;
  const incoming: TimelineRefreshScope =
    Number.isSafeInteger(id) && id > 0 && !changed.source
      ? { kind: "entries", conversationIds: new Set([id]) }
      : { kind: "tail", minimum: changed.source };
  if (!pending || pending.sessionId !== sessionId) {
    return { sessionId, scope: incoming };
  }
  const previous = pending.scope;
  if (previous.kind === "entries" && incoming.kind === "entries") {
    return {
      sessionId,
      scope: {
        kind: "entries",
        conversationIds: new Set([
          ...previous.conversationIds,
          ...incoming.conversationIds,
        ]),
      },
    };
  }
  const before = previous.kind === "tail" ? previous.minimum : undefined;
  const next = incoming.kind === "tail" ? incoming.minimum : undefined;
  const minimum =
    !next ||
    (before?.generation === next.generation &&
      before.commitSeq > next.commitSeq)
      ? before
      : next;
  return { sessionId, scope: { kind: "tail", minimum } };
}
