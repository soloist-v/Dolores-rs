/** Provenance is separate from the model wire role (which may still be user). */
export function collaborationSource(
  metadata: Record<string, unknown> | null | undefined,
): string | null {
  const origin = metadata?.input_origin;
  if (!origin || typeof origin !== "object") return null;
  const source = origin as Record<string, unknown>;
  if (source.kind === "agent")
    return `Agent message · ${String(source.sender_agent ?? "")}`;
  if (source.kind === "delegation")
    return `Delegated task · ${String(source.parent_agent ?? "")}`;
  if (source.kind === "runtime_notice")
    return `Agent finished · ${String(source.child_agent ?? "")}`;
  return null;
}
