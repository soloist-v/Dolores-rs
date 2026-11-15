import type { ChatItem } from "../../api/contracts/chat";
import type { StreamPreview } from "../../app/streamPreviewState";
import type { ContextRecoverySnapshot } from "../../app/contextRecoveryState";
import type { AgentRunError } from "../../api/contracts/events";
import { agentRunErrorMessage } from "../../lib/format";
export function projectTimeline(
  timeline: ChatItem[],
  sessionId: string,
  preview: StreamPreview | null,
  contextRecovery: ContextRecoverySnapshot | null,
  runFailure: AgentRunError | null,
): ChatItem[] {
  const activeStreamPreview =
    preview?.sessionId === sessionId &&
    preview.parts.some((part) => part.text.trim())
      ? preview
      : null;
  const items = [...timeline];
  if (activeStreamPreview) {
    activeStreamPreview.parts.forEach((part, partIndex) => {
      items.push({
        id: Number.MIN_SAFE_INTEGER,
        sessionId: sessionId,
        partIndex,
        ts: "",
        kind: "assistant",
        role: "assistant",
        content: part.kind === "text" ? part.text : "",
        reasoning: part.kind === "reasoning" ? part.text : null,
        status: "running",
        metadata: { streaming: true },
      });
    });
  }
  if (contextRecovery) {
    items.push({
      id: Number.MIN_SAFE_INTEGER + 1,
      sessionId: sessionId,
      partIndex: 0,
      ts: "",
      kind: "context_recovery",
      role: "assistant",
      content: "",
      status: "running",
      metadata: {
        contextRecovery: true,
        startedAt: contextRecovery.startedAt,
        events: contextRecovery.events,
      },
    });
  }
  if (runFailure) {
    items.push({
      id: Number.MIN_SAFE_INTEGER + 2,
      sessionId: sessionId,
      partIndex: 0,
      ts: "",
      kind: "run_failure",
      role: null,
      content: agentRunErrorMessage(runFailure),
      status: "error",
    });
  }
  return items;
}
