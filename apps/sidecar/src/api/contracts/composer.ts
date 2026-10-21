import type { SessionSummary } from "./sessions";
import type { ChatItem } from "./chat";

import type { ExistingProjectContext } from "../../app/homeProjects";

export type ImageAttachmentMeta = {
  imageId?: string;
  label?: string;
  mime?: string;
  source?: string;
  sourceKind?: string;
  status?: string;
  origin?: string;
  toolName?: string;
  toolCallId?: string;
  description?: string;
};

export type ComposerAttachmentKind = "image" | "file";

export type ComposerAttachmentSource = "clipboard" | "path";

export type ComposerAttachment = {
  id: string;
  kind: ComposerAttachmentKind;
  source: ComposerAttachmentSource;
  label: string;
  mime?: string;
  path?: string;
  previewUrl?: string;
  file?: globalThis.File;
};

export type SendAttachment = {
  kind: ComposerAttachmentKind;
  source: ComposerAttachmentSource;
  label: string;
  mime?: string;
  path?: string;
  dataBase64?: string;
};

export type ComposerReferenceKind = "session" | "file" | "directory";

export type ComposerReference = {
  id: string;
  kind: ComposerReferenceKind;
  label: string;
  sessionId?: string;
  path?: string;
};

export type ProjectContext =
  | ExistingProjectContext
  | {
      kind: "draft";
      label: string;
      path: string;
    };

export type AddProjectDraft = {
  name: string;
  path: string;
};

export type SendSessionContext = {
  project:
    | { kind: "existing"; projectId: string }
    | { kind: "draft"; name: string; rootPath: string };
};

export type SendReference = Omit<ComposerReference, "id">;

export type ComposerMentionState = {
  start: number;
  end: number;
  query: string;
  activeIndex: number;
};

export type ComposerMentionOption =
  | {
      kind: "project-picker";
      id: "project-picker";
      label: string;
      detail: string;
    }
  | { kind: "image-picker"; id: "image-picker"; label: string; detail: string }
  | { kind: "file-picker"; id: "file-picker"; label: string; detail: string }
  | {
      kind: "directory-picker";
      id: "directory-picker";
      label: string;
      detail: string;
    }
  | {
      kind: "session-picker";
      id: "session-picker";
      label: string;
      detail: string;
    };

export type SessionReferenceRow = {
  id: string;
  projectId: string;
  title: string;
  workspace: string;
  updatedAt: string;
};

export type SessionReferencePage = {
  items: SessionReferenceRow[];
  offset: number;
  hasMore: boolean;
};

export type ReferenceDirectoryEntry = {
  name: string;
  path: string;
  kind: "file" | "directory";
  size?: number | null;
  modifiedAt?: string | null;
};

export type ReferenceDirectoryPage = {
  currentPath: string;
  parentPath?: string | null;
  entries: ReferenceDirectoryEntry[];
  offset: number;
  hasMore: boolean;
};

export type ReferencePickerState = {
  kind: "project" | "session" | "file" | "directory";
};

export type SendUserInputResponse = {
  session: SessionSummary;
  sessions: SessionSummary[];
  timeline: ChatItem[];
  timelineOlderCursor: string | null;
  status: string;
  finalAnswer?: string | null;
};
