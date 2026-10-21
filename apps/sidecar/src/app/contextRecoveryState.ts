export type ContextRecoveryNotification = {
  sessionId: string;
  state: "start" | "progress" | "end";
  message?: string | null;
};

export type ContextRecoveryEventItem = {
  sequence: number;
  message: string;
  timestamp: number;
};

export type ContextRecoverySnapshot = {
  sessionId: string;
  startedAt: number;
  events: ContextRecoveryEventItem[];
};

export type ContextRecoverySnapshots = Record<string, ContextRecoverySnapshot>;

export function applyContextRecoveryState(
  current: ContextRecoverySnapshots,
  notification: ContextRecoveryNotification,
  now = Date.now(),
): ContextRecoverySnapshots {
  if (notification.state === "start") {
    if (current[notification.sessionId]) {
      return current;
    }
    return {
      ...current,
      [notification.sessionId]: {
        sessionId: notification.sessionId,
        startedAt: now,
        events: [
          {
            sequence: 0,
            message: "Context recovery started",
            timestamp: now,
          },
        ],
      },
    };
  }

  if (notification.state === "progress") {
    const snapshot = current[notification.sessionId];
    const message = notification.message?.trim();
    if (
      !snapshot ||
      !message ||
      snapshot.events.some((event) => event.message === message)
    ) {
      return current;
    }
    const sequence =
      (snapshot.events[snapshot.events.length - 1]?.sequence ?? -1) + 1;
    return {
      ...current,
      [notification.sessionId]: {
        ...snapshot,
        events: [
          ...snapshot.events,
          { sequence, message, timestamp: now },
        ].slice(-8),
      },
    };
  }

  return clearContextRecovery(current, notification.sessionId);
}

export function clearContextRecovery(
  current: ContextRecoverySnapshots,
  sessionId: string,
): ContextRecoverySnapshots {
  if (!current[sessionId]) {
    return current;
  }
  const next = { ...current };
  delete next[sessionId];
  return next;
}
