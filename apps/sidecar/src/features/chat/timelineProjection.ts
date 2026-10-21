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
    (preview.text.trim() || preview.reasoning.trim())
      ? preview
      : null;
  const items = [...timeline];
  let tailSeq = items[items.length - 1]?.itemSeq ?? 0;
  if (activeStreamPreview) {
    tailSeq += 1;
    items.push({
      id: Number.MIN_SAFE_INTEGER,
      sessionId: sessionId,
      itemSeq: tailSeq,
      ts: "",
      kind: "assistant",
      role: "assistant",
      content: activeStreamPreview.text,
      reasoning: activeStreamPreview.reasoning,
      status: "running",
      metadata: { streaming: true },
    });
  }
  if (contextRecovery) {
    tailSeq += 1;
    items.push({
      id: Number.MIN_SAFE_INTEGER + 1,
      sessionId: sessionId,
      itemSeq: tailSeq,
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
    tailSeq += 1;
    items.push({
      id: Number.MIN_SAFE_INTEGER + 2,
      sessionId: sessionId,
      itemSeq: tailSeq,
      ts: "",
      kind: "run_failure",
      role: null,
      content: agentRunErrorMessage(runFailure),
      status: "error",
    });
  }
  return items;
}
