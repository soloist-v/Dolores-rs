import type { ConversationRun } from "../api/contracts/chat";

export const TIMELINE_INITIAL_FIRST_ITEM_INDEX = 1_000_000;

export type TimelineWindowItem = {
  id: number;
};

export type TimelineWindowEntry<T extends TimelineWindowItem> = {
  conversationId: number;
  items: T[];
};

export type TimelineWindowStatus = "idle" | "loading" | "ready" | "error";

export type TimelineWindowState<T extends TimelineWindowItem> = {
  run: ConversationRun | null;
  sessionId: string | null;
  generation: number;
  entries: TimelineWindowEntry<T>[];
  olderCursor: string | null;
  initialStatus: TimelineWindowStatus;
  olderStatus: TimelineWindowStatus;
  firstItemIndex: number;
  initialError: string | null;
  olderError: string | null;
};

export type TimelineRequestToken = {
  sessionId: string;
  generation: number;
};

export type TimelineOlderRequestToken = TimelineRequestToken & {
  cursor: string;
};

export function createTimelineWindowState<
  T extends TimelineWindowItem,
>(): TimelineWindowState<T> {
  return {
    run: null,
    sessionId: null,
    generation: 0,
    entries: [],
    olderCursor: null,
    initialStatus: "idle",
    olderStatus: "idle",
    firstItemIndex: TIMELINE_INITIAL_FIRST_ITEM_INDEX,
    initialError: null,
    olderError: null,
  };
}

export function beginTimelineOpen<T extends TimelineWindowItem>(
  state: TimelineWindowState<T>,
  sessionId: string,
): TimelineWindowState<T> {
  return {
    ...createTimelineWindowState<T>(),
    sessionId,
    generation: state.generation + 1,
    initialStatus: "loading",
  };
}

export function timelineRequestToken<T extends TimelineWindowItem>(
  state: TimelineWindowState<T>,
): TimelineRequestToken | null {
  return state.sessionId == null
    ? null
    : { sessionId: state.sessionId, generation: state.generation };
}

export function completeTimelineOpen<T extends TimelineWindowItem>(
  state: TimelineWindowState<T>,
  token: TimelineRequestToken,
  items: T[],
  olderCursor: string | null,
  run: ConversationRun | null = null,
): TimelineWindowState<T> {
  if (!ownsRequest(state, token) || state.initialStatus !== "loading") {
    return state;
  }
  return {
    ...state,
    run,
    entries: groupTimelineItems(items),
    olderCursor,
    initialStatus: "ready",
    olderStatus: "idle",
    firstItemIndex: TIMELINE_INITIAL_FIRST_ITEM_INDEX,
    initialError: null,
    olderError: null,
  };
}

export function failTimelineOpen<T extends TimelineWindowItem>(
  state: TimelineWindowState<T>,
  token: TimelineRequestToken,
  message: string,
): TimelineWindowState<T> {
  if (!ownsRequest(state, token) || state.initialStatus !== "loading") {
    return state;
  }
  return { ...state, initialStatus: "error", initialError: message };
}

export function beginTimelineOlder<T extends TimelineWindowItem>(
  state: TimelineWindowState<T>,
): { state: TimelineWindowState<T>; token: TimelineOlderRequestToken | null } {
  if (
    state.sessionId == null ||
    state.olderCursor == null ||
    state.initialStatus !== "ready" ||
    state.olderStatus === "loading"
  ) {
    return { state, token: null };
  }
  return {
    state: { ...state, olderStatus: "loading", olderError: null },
    token: {
      sessionId: state.sessionId,
      generation: state.generation,
      cursor: state.olderCursor,
    },
  };
}

export function completeTimelineOlder<T extends TimelineWindowItem>(
  state: TimelineWindowState<T>,
  token: TimelineOlderRequestToken,
  items: T[],
  olderCursor: string | null,
): TimelineWindowState<T> {
  if (!ownsOlderRequest(state, token)) {
    return state;
  }
  if (olderCursor != null && olderCursor === token.cursor) {
    return {
      ...state,
      olderStatus: "error",
      olderError: "Timeline pagination cursor did not advance.",
    };
  }

  const incoming = groupTimelineItems(items);
  const knownIds = new Set(state.entries.map((entry) => entry.conversationId));
  const addedRenderedItems = incoming.reduce(
    (count, entry) =>
      count + (knownIds.has(entry.conversationId) ? 0 : entry.items.length),
    0,
  );
  return {
    ...state,
    entries: mergeTimelineEntries(state.entries, incoming),
    olderCursor,
    olderStatus: "idle",
    firstItemIndex: Math.max(0, state.firstItemIndex - addedRenderedItems),
    olderError: null,
  };
}

export function failTimelineOlder<T extends TimelineWindowItem>(
  state: TimelineWindowState<T>,
  token: TimelineOlderRequestToken,
  message: string,
): TimelineWindowState<T> {
  if (!ownsOlderRequest(state, token)) {
    return state;
  }
  return { ...state, olderStatus: "error", olderError: message };
}

export function reconcileTimelineTail<T extends TimelineWindowItem>(
  state: TimelineWindowState<T>,
  token: TimelineRequestToken,
  items: T[],
  initialOlderCursor: string | null,
  run: ConversationRun | null = null,
): TimelineWindowState<T> {
  if (!ownsRequest(state, token)) {
    return state;
  }
  if (state.initialStatus !== "ready") {
    return completeTimelineOpen(state, token, items, initialOlderCursor, run);
  }
  return {
    ...state,
    run,
    entries: mergeTimelineEntries(state.entries, groupTimelineItems(items)),
  };
}

export function reconcileTimelineEntries<T extends TimelineWindowItem>(
  state: TimelineWindowState<T>,
  token: TimelineRequestToken,
  entries: TimelineWindowEntry<T>[],
  run: ConversationRun | null = null,
): TimelineWindowState<T> {
  if (!ownsRequest(state, token)) {
    return state;
  }
  return {
    ...state,
    run,
    entries: mergeTimelineEntries(state.entries, entries),
  };
}

export function replaceTimelineAfterTruncate<T extends TimelineWindowItem>(
  state: TimelineWindowState<T>,
  sessionId: string,
  items: T[],
  run: ConversationRun | null = null,
): TimelineWindowState<T> {
  return {
    ...createTimelineWindowState<T>(),
    run,
    sessionId,
    generation: state.generation + 1,
    entries: groupTimelineItems(items),
    initialStatus: "ready",
  };
}

export function resetTimelineWindow<T extends TimelineWindowItem>(
  state: TimelineWindowState<T>,
): TimelineWindowState<T> {
  return {
    ...createTimelineWindowState<T>(),
    generation: state.generation + 1,
  };
}

export function selectTimelineItems<T extends TimelineWindowItem>(
  state: TimelineWindowState<T>,
): T[] {
  return state.entries.flatMap((entry) => entry.items);
}

function groupTimelineItems<T extends TimelineWindowItem>(
  items: T[],
): TimelineWindowEntry<T>[] {
  const groups = new Map<number, T[]>();
  for (const item of items) {
    const group = groups.get(item.id);
    if (group) {
      group.push(item);
    } else {
      groups.set(item.id, [item]);
    }
  }
  return [...groups.entries()]
    .sort(([left], [right]) => left - right)
    .map(([conversationId, groupedItems]) => ({
      conversationId,
      items: groupedItems,
    }));
}

function mergeTimelineEntries<T extends TimelineWindowItem>(
  current: TimelineWindowEntry<T>[],
  incoming: TimelineWindowEntry<T>[],
): TimelineWindowEntry<T>[] {
  if (incoming.length === 0) {
    return current;
  }
  const merged = new Map(current.map((entry) => [entry.conversationId, entry]));
  for (const entry of incoming) {
    merged.set(entry.conversationId, {
      conversationId: entry.conversationId,
      items: [...entry.items],
    });
  }
  return [...merged.values()].sort(
    (left, right) => left.conversationId - right.conversationId,
  );
}

function ownsRequest<T extends TimelineWindowItem>(
  state: TimelineWindowState<T>,
  token: TimelineRequestToken,
): boolean {
  return (
    state.sessionId === token.sessionId && state.generation === token.generation
  );
}

function ownsOlderRequest<T extends TimelineWindowItem>(
  state: TimelineWindowState<T>,
  token: TimelineOlderRequestToken,
): boolean {
  return ownsRequest(state, token) && state.olderCursor === token.cursor;
}
