export type ToolOrigin =
  | { kind: "built_in"; tool_name: string }
  | { kind: "mcp"; server_id: string; remote_tool_name: string };

export type ToolIconTheme = "light" | "dark";

export type ToolIcon = {
  src: string;
  mimeType?: string | null;
  sizes?: string[] | null;
  theme?: ToolIconTheme | null;
};

export type ToolIconCatalogEntry = {
  origin: ToolOrigin;
  icons: ToolIcon[];
};

export type ToolStatusIndicator = {
  symbol: string;
  label: string;
};

export function toolStatusIndicator(status: string): ToolStatusIndicator {
  switch (
    status
      .trim()
      .toLowerCase()
      .replace(/[\s-]+/g, "_")
  ) {
    case "ready":
    case "completed":
    case "success":
    case "succeeded":
      return { symbol: "✅", label: "Completed" };
    case "running":
    case "in_progress":
      return { symbol: "⏳", label: "Running" };
    case "pending":
    case "waiting":
      return { symbol: "⏸️", label: "Waiting" };
    case "error":
    case "failed":
      return { symbol: "❌", label: "Failed" };
    case "cancelled":
    case "canceled":
    case "stopped":
    case "interrupted":
    case "shutdown":
    case "runtime_stopped":
      return { symbol: "⏹️", label: "Stopped" };
    default:
      return { symbol: "❔", label: status.trim() || "Unknown status" };
  }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function toolOriginFromMetadata(
  metadata: Record<string, unknown> | null | undefined,
  toolCallId: string | null | undefined,
): ToolOrigin | null {
  if (!toolCallId || !isRecord(metadata?.tool_calls)) {
    return null;
  }
  const call = metadata.tool_calls[toolCallId];
  if (!isRecord(call) || !isRecord(call.origin)) {
    return null;
  }
  const origin = call.origin;
  if (origin.kind === "built_in" && typeof origin.tool_name === "string") {
    return { kind: "built_in", tool_name: origin.tool_name };
  }
  if (
    origin.kind === "mcp" &&
    typeof origin.server_id === "string" &&
    typeof origin.remote_tool_name === "string"
  ) {
    return {
      kind: "mcp",
      server_id: origin.server_id,
      remote_tool_name: origin.remote_tool_name,
    };
  }
  return null;
}

export function toolOriginKey(origin: ToolOrigin): string {
  return origin.kind === "mcp"
    ? JSON.stringify([origin.kind, origin.server_id, origin.remote_tool_name])
    : JSON.stringify([origin.kind, origin.tool_name]);
}

export function selectToolIcon(
  icons: readonly ToolIcon[],
  preferredTheme: ToolIconTheme,
): ToolIcon | null {
  const usable = icons.filter((icon) => icon.src.trim().length > 0);
  return (
    usable.find((icon) => icon.theme === preferredTheme) ??
    usable.find((icon) => icon.theme == null) ??
    usable[0] ??
    null
  );
}
