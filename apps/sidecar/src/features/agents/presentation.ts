import type { AgentOverviewEntry } from "../../api/contracts/agents";

export function activityLabel(activity: string): string {
  return (
    (
      {
        calling_model: "Responding",
        executing_tools: "Using tools",
        awaiting_input: "Waiting for input",
        awaiting_messages: "Waiting for messages",
        joining_children: "Waiting for agents",
        recovering: "Recovering context",
        preparing: "Preparing",
        queued: "Queued",
        draining: "Finishing",
        idle: "Idle",
        opening: "Opening",
        closing: "Closing",
        closed: "Closed",
      } as Record<string, string>
    )[activity] ?? activity.replaceAll("_", " ")
  );
}

/** Stable parent-first traversal, retaining orphans and tolerating corrupt cycles. */
export function treeRows(
  entries: AgentOverviewEntry[],
): Array<{ entry: AgentOverviewEntry; depth: number }> {
  const ids = new Set(entries.map((e) => e.agent.id));
  const children = new Map<string | null, AgentOverviewEntry[]>();
  for (const entry of entries) {
    const parent =
      entry.agent.parent_id && ids.has(entry.agent.parent_id)
        ? entry.agent.parent_id
        : null;
    const siblings = children.get(parent) ?? [];
    siblings.push(entry);
    children.set(parent, siblings);
  }
  const result: Array<{ entry: AgentOverviewEntry; depth: number }> = [],
    visited = new Set<string>();
  function visit(entry: AgentOverviewEntry, depth: number) {
    if (visited.has(entry.agent.id)) return;
    visited.add(entry.agent.id);
    result.push({ entry, depth });
    for (const child of children.get(entry.agent.id) ?? [])
      visit(child, depth + 1);
  }
  for (const root of children.get(null) ?? []) visit(root, 0);
  for (const entry of entries) visit(entry, 0);
  return result;
}
