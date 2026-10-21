const protocols = new Set([
  "http:",
  "https:",
  "mailto:",
  "irc:",
  "ircs:",
  "xmpp:",
]);
/** Preserve Markdown's URL filtering when switching rendering libraries. */
export function markdownUrl(value: unknown): string | undefined {
  if (typeof value !== "string") return undefined;
  try {
    return protocols.has(new URL(value, "https://markdown.invalid").protocol)
      ? value
      : undefined;
  } catch {
    return undefined;
  }
}
