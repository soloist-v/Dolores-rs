import type { ImageAttachmentMeta } from "../../api/contracts/composer";
import type { ComposerAttachment } from "../../api/contracts/composer";
import type { SendAttachment } from "../../api/contracts/composer";
import type { ComposerReference } from "../../api/contracts/composer";
import type { ProjectContext } from "../../api/contracts/composer";
import type { SendSessionContext } from "../../api/contracts/composer";
import type { SendReference } from "../../api/contracts/composer";
import type { ComposerMentionState } from "../../api/contracts/composer";
import type { ComposerMentionOption } from "../../api/contracts/composer";
import { isRecord } from "../../lib/format";
import { asString } from "../../lib/format";

export const COMPOSER_MIN_HEIGHT = 64;

export const COMPOSER_MAX_HEIGHT = 192;

export const COMPOSER_CONTEXT_OPTIONS: ComposerMentionOption[] = [
  {
    kind: "project-picker",
    id: "project-picker",
    label: "Projects",
    detail: "Choose where this task belongs",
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

export const MAX_COMPOSER_REFERENCES = 12;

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
  includeProjects: boolean,
): ComposerMentionOption[] {
  const needle = query.trim().toLowerCase();
  return COMPOSER_CONTEXT_OPTIONS.filter(
    (option) =>
      (includeProjects || option.kind !== "project-picker") &&
      (!needle ||
        `${option.label}\n${option.detail}`.toLowerCase().includes(needle)),
  );
}

export function composerReferenceKey(reference: ComposerReference): string {
  return `${reference.kind}:${reference.sessionId || reference.path || reference.label}`;
}

export function serializeReferences(
  references: ComposerReference[],
): SendReference[] {
  return references.map(({ kind, label, sessionId, path }) => ({
    kind,
    label,
    sessionId,
    path,
  }));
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

export async function serializeAttachments(
  attachments: ComposerAttachment[],
): Promise<SendAttachment[]> {
  const out: SendAttachment[] = [];
  for (const attachment of attachments) {
    if (attachment.source === "path") {
      out.push({
        kind: attachment.kind,
        source: attachment.source,
        label: attachment.label,
        mime: attachment.mime,
        path: attachment.path,
      });
      continue;
    }

    if (attachment.file) {
      out.push({
        kind: attachment.kind,
        source: attachment.source,
        label: attachment.label,
        mime: attachment.mime || attachment.file.type,
        dataBase64: await fileToBase64(attachment.file),
      });
    }
  }
  return out;
}

export function fileToBase64(file: globalThis.File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () =>
      reject(reader.error ?? new Error("Failed to read attachment"));
    reader.onload = () => {
      const value = String(reader.result ?? "");
      const comma = value.indexOf(",");
      resolve(comma >= 0 ? value.slice(comma + 1) : value);
    };
    reader.readAsDataURL(file);
  });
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

export function fileExtension(path: string): string {
  const name = fileNameFromPath(path);
  const index = name.lastIndexOf(".");
  return index >= 0 ? name.slice(index + 1).toLowerCase() : "";
}

export function isImagePath(path: string): boolean {
  return ["png", "jpg", "jpeg", "webp", "gif", "svg"].includes(
    fileExtension(path),
  );
}

export function mimeFromPath(path: string): string | undefined {
  switch (fileExtension(path)) {
    case "png":
      return "image/png";
    case "jpg":
    case "jpeg":
      return "image/jpeg";
    case "webp":
      return "image/webp";
    case "gif":
      return "image/gif";
    case "svg":
      return "image/svg+xml";
    case "pdf":
      return "application/pdf";
    case "txt":
      return "text/plain";
    case "md":
      return "text/markdown";
    default:
      return undefined;
  }
}

export function revokeAttachmentPreview(attachment: ComposerAttachment) {
  if (attachment.previewUrl) {
    URL.revokeObjectURL(attachment.previewUrl);
  }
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

export function resizeComposerTextarea(textarea: HTMLTextAreaElement | null) {
  if (!textarea) {
    return;
  }
  textarea.style.height = "0px";
  const contentHeight = textarea.scrollHeight;
  const nextHeight = Math.min(
    COMPOSER_MAX_HEIGHT,
    Math.max(COMPOSER_MIN_HEIGHT, contentHeight),
  );
  textarea.style.height = `${nextHeight}px`;
  textarea.style.overflowY =
    contentHeight > COMPOSER_MAX_HEIGHT ? "auto" : "hidden";
}
