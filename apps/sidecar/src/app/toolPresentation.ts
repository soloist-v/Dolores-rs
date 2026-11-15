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

export type ToolPresentation = {
  executionRevision?: number;
  snapshotId: string;
  displayName: string;
  emoji: string;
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
