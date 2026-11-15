export type FileSource =
  | { kind: "host_path"; hostId: string; path: string }
  | { kind: "upload"; uploadId: string }
  | { kind: "owned_file"; fileId: string };
export type ConversationBoundary = {
  storeGeneration: string;
  throughCommitSeq: number;
  throughMessageSeq: number;
  historyRevision: number;
};
export type InputResource =
  | { kind: "file_reference"; label: string; source: FileSource }
  | { kind: "directory_reference"; label: string; hostId: string; path: string }
  | {
      kind: "conversation_reference";
      label: string;
      sessionId: string;
      boundary: ConversationBoundary;
    }
  | { kind: "text_attachment"; label: string; source: FileSource }
  | {
      kind: "image_attachment";
      label: string;
      source: FileSource;
      detail?: "auto" | "low" | "high";
    };
export type UserDocument = {
  version: 1;
  body: string;
  resources: Record<string, InputResource>;
};
export type ExecutionSettings = {
  modelId: string;
  modelParameters: Record<string, unknown>;
};
export type AgentConfiguration = {
  binding: {
    projectId: string;
    workspace: { kind: string; canonicalPath: string };
  };
  execution: ExecutionSettings;
  revision: number;
  capabilities: Record<
    string,
    { editable: boolean; reason?: string; effectiveAt: string }
  >;
};
export type InputUpload = {
  uploadId: string;
  draftId: string;
  label: string;
  mime: string;
  fileId: string;
  byteLength: number;
  createdAt: number;
};
export type InputHost = {
  hostId: string;
  limits: {
    bodyBytes: number;
    resources: number;
    occurrences: number;
    fileBytes: number;
    totalBytes: number;
  };
};
