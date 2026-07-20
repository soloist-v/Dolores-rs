export type ContinuationTimelineItem = {
  kind: string;
  role?: string | null;
  status: string;
  metadata?: Record<string, unknown> | null;
};

// A partial assistant row is the original continuation case: the backend
// persisted some output, but did not mark it as the final response.
export function timelineCanContinue(
  timeline: ContinuationTimelineItem[],
): boolean {
  if (timeline.length === 0) {
    return false;
  }
  const last = timeline[timeline.length - 1];
  if (last.kind !== "assistant") {
    return false;
  }
  if (last.status === "completed") {
    return false;
  }
  return last.metadata?.is_end !== true;
}

export function shouldShowContinue({
  timeline,
  hasRunFailure,
  runIsRunning,
}: {
  timeline: ContinuationTimelineItem[];
  hasRunFailure: boolean;
  runIsRunning: boolean;
}): boolean {
  if (runIsRunning) {
    return false;
  }
  if (hasRunFailure) {
    return true;
  }
  const last = timeline[timeline.length - 1];
  return last?.role === "user" || timelineCanContinue(timeline);
}
