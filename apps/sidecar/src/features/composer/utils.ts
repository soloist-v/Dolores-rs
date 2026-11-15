import type { ImageAttachmentMeta } from "../../api/contracts/composer";
import type { ComposerReference } from "../../api/contracts/composer";
import type { ProjectContext } from "../../api/contracts/composer";
import type { SendSessionContext } from "../../api/contracts/composer";
import type { ComposerMentionState } from "../../api/contracts/composer";
import type { ComposerMentionOption } from "../../api/contracts/composer";
import { isRecord } from "../../lib/format";
import { asString } from "../../lib/format";

export const COMPOSER_CONTEXT_OPTIONS: ComposerMentionOption[] = [
  {
    kind: "upload-picker",
    id: "upload-picker",
    label: "Upload files",
    detail: "Reference files from this device",
  },
  {
    kind: "text-picker",
    id: "text-picker",
    label: "Attach text",
    detail: "Include the full text at this position",
  },
  {
    kind: "session-picker",
    id: "session-picker",
    label: "Sessions",
    detail: "Reference another conversation",
  },
  {
    kind: "image-picker",
    id: "image-picker",
    label: "Images",
    detail: "Attach one or more images",
  },
  {
    kind: "file-picker",
    id: "file-picker",
    label: "Files",
    detail: "Choose one or more files",
  },
  {
    kind: "directory-picker",
    id: "directory-picker",
    label: "Folders",
    detail: "Choose one or more directories",
  },
];

export function createAttachmentId(): string {
  return typeof crypto !== "undefined" && "randomUUID" in crypto
    ? crypto.randomUUID()
    : `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`;
}

export function movePickerActiveIndex(
  current: number,
  itemCount: number,
  direction: -1 | 1,
): number {
  if (itemCount <= 0) {
    return 0;
  }
  const boundedCurrent = Math.min(Math.max(0, current), itemCount - 1);
  return (boundedCurrent + direction + itemCount) % itemCount;
}

export function findComposerMention(
  text: string,
  caret: number,
): Omit<ComposerMentionState, "activeIndex"> | null {
  const prefix = text.slice(0, caret);
  const start = prefix.lastIndexOf("@");
  if (start < 0) {
    return null;
  }
  const preceding = start > 0 ? prefix[start - 1] : "";
  if (preceding && !/\s/.test(preceding)) {
    return null;
  }
  const query = prefix.slice(start + 1);
  if (/\s|@/.test(query)) {
    return null;
  }
  return { start, end: caret, query };
}

export function buildComposerMentionOptions(
  query: string,
): ComposerMentionOption[] {
  const needle = query.trim().toLowerCase();
  return COMPOSER_CONTEXT_OPTIONS.filter(
    (option) =>
      !needle ||
      `${option.label}\n${option.detail}`.toLowerCase().includes(needle),
  );
}

export function serializeProjectContext(
  project: ProjectContext | null,
): SendSessionContext | null {
  if (!project) {
    return null;
  }
  return {
    project:
      project.kind === "existing"
        ? { kind: "existing", projectId: project.projectId }
        : { kind: "draft", name: project.label, rootPath: project.path },
  };
}

export function normalizeDialogPaths(
  value: string | string[] | null,
): string[] {
  if (Array.isArray(value)) {
    return value;
  }
  return value ? [value] : [];
}

export function fileNameFromPath(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() || "attachment";
}

export function projectNameFromPath(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() || path || "Project";
}

export function formatFileSize(size: number): string {
  if (size < 1_024) {
    return `${size} B`;
  }
  if (size < 1_048_576) {
    return `${(size / 1_024).toFixed(1)} KB`;
  }
  if (size < 1_073_741_824) {
    return `${(size / 1_048_576).toFixed(1)} MB`;
  }
  return `${(size / 1_073_741_824).toFixed(1)} GB`;
}

export function parseImageAttachmentMeta(
  text: string,
): ImageAttachmentMeta | undefined {
  const prefix = "Dolores image attachment:";
  const trimmed = text.trim();
  if (!trimmed.startsWith(prefix)) {
    return undefined;
  }

  try {
    const value = JSON.parse(trimmed.slice(prefix.length).trim());
    if (!isRecord(value)) {
      return undefined;
    }
    return {
      imageId: asString(value.image_id),
      label: asString(value.label),
      mime: asString(value.mime),
      source: asString(value.source),
      sourceKind: asString(value.source_kind),
      status: asString(value.status),
      origin: asString(value.origin),
      toolName: asString(value.tool_name),
      toolCallId: asString(value.tool_call_id),
      description: asString(value.description),
    };
  } catch {
    return undefined;
  }
}
