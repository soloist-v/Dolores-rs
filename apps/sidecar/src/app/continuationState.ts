import type { ConversationRun } from "../api/contracts/chat";

/** Message sealing is independent of whether a Run completed its task. */
export function shouldShowContinue({
  run,
  runIsRunning,
}: {
  run: ConversationRun | null;
  runIsRunning: boolean;
}): boolean {
  return (
    !runIsRunning &&
    run?.resolution != null &&
    run.resolution.kind !== "completed"
  );
}
