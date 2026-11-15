import type { SidecarController } from "../../../state/controller";
import type {
  InputHost,
  InputResource,
  InputUpload,
  ConversationBoundary,
  UserDocument,
} from "../../../api/contracts/inputDocument";
import type { ComposerReference } from "../../../api/contracts/composer";
import { apiRequest, apiResourceUrl } from "../../../api/client";
import { fileNameFromPath } from "../utils";
import { remapDocument } from "../document/editorModel";
import type { EditorAnchor } from "../document/model";
export function createResourceActions(app: SidecarController) {
  let pickerAnchor: EditorAnchor | undefined;
  const host = () => apiRequest<InputHost>("input_document_host");
  function capture() {
    pickerAnchor = app.composerTextareaRef.current?.anchor();
  }
  function target() {
    const anchor = pickerAnchor ?? app.composerTextareaRef.current?.anchor();
    pickerAnchor = undefined;
    return {
      editor: app.composerTextareaRef.current,
      anchor,
      draftId: app.composerDraftId,
    };
  }
  async function upload(
    file: Blob,
    label: string,
    draftId: string,
  ): Promise<InputUpload> {
    const query = new URLSearchParams({
      draftId,
      label,
      mime: file.type || "application/octet-stream",
    });
    const response = await fetch(
      apiResourceUrl(`/api/input_resources?${query}`),
      { method: "POST", credentials: "include", body: file },
    );
    if (!response.ok) throw Error(await response.text());
    return response.json();
  }
  async function addReferences(next: ComposerReference[]) {
    const saved = target();
    app.beginResourcePreparation(saved.draftId);
    try {
      const currentHost = await host();
      const resources: InputResource[] = [];
      for (const reference of next) {
        if (reference.kind === "session") {
          const boundary = await apiRequest<ConversationBoundary>(
            "input_conversation_boundary",
            { request: { sessionId: reference.sessionId } },
          );
          resources.push({
            kind: "conversation_reference",
            sessionId: reference.sessionId!,
            boundary,
            label: reference.label,
          });
        } else if (reference.kind === "directory")
          resources.push({
            kind: "directory_reference",
            hostId: currentHost.hostId,
            path: reference.path!,
            label: reference.label,
          });
        else
          resources.push({
            kind: "file_reference",
            source: {
              kind: "host_path",
              hostId: currentHost.hostId,
              path: reference.path!,
            },
            label: reference.label,
          });
      }
      if (
        saved.draftId !== app.composerDraftId ||
        !saved.editor?.insertResources(resources, saved.anchor)
      )
        throw Error("The insertion location is no longer available");
      pickerAnchor = undefined;
    } finally {
      app.finishResourcePreparation(saved.draftId);
    }
  }
  async function addFiles(
    files: File[],
    kind?: "image_attachment" | "text_attachment" | "file_reference",
  ) {
    const saved = target();
    app.beginResourcePreparation(saved.draftId);
    try {
      const resources: InputResource[] = [];
      for (const file of files) {
        const asset = await upload(
          file,
          file.name || "Pasted image",
          saved.draftId,
        );
        resources.push({
          kind:
            kind ??
            (file.type.startsWith("image/")
              ? "image_attachment"
              : "file_reference"),
          label: asset.label,
          source: { kind: "upload", uploadId: asset.uploadId },
        });
      }
      if (
        saved.draftId !== app.composerDraftId ||
        !saved.editor?.insertResources(resources, saved.anchor)
      )
        throw Error("The insertion location is no longer available");
      pickerAnchor = undefined;
    } finally {
      app.finishResourcePreparation(saved.draftId);
    }
  }
  async function addPaths(paths: string[]) {
    const saved = target();
    app.beginResourcePreparation(saved.draftId);
    try {
      const resources: InputResource[] = [];
      for (const path of paths) {
        const asset = await apiRequest<InputUpload>("prepare_input_resource", {
          request: { path, draftId: saved.draftId },
        });
        resources.push({
          kind: "image_attachment",
          label: fileNameFromPath(path),
          source: { kind: "upload", uploadId: asset.uploadId },
        });
      }
      if (
        saved.draftId !== app.composerDraftId ||
        !saved.editor?.insertResources(resources, saved.anchor)
      )
        throw Error("The insertion location is no longer available");
      pickerAnchor = undefined;
    } finally {
      app.finishResourcePreparation(saved.draftId);
    }
  }
  async function pasteFragment(fragment: {
    document: UserDocument;
    draftId: string;
    sessionId: string | null;
  }) {
    const saved = target();
    app.beginResourcePreparation(saved.draftId);
    try {
      const next = remapDocument(fragment.document);
      for (const resource of Object.values(next.resources)) {
        if (!("source" in resource)) continue;
        const source = resource.source;
        if (source.kind === "host_path") continue;
        const path =
          source.kind === "upload"
            ? `/api/input_resources/${encodeURIComponent(source.uploadId)}?draftId=${encodeURIComponent(fragment.draftId)}`
            : `/api/sessions/${encodeURIComponent(fragment.sessionId ?? "")}/files/${source.fileId}`;
        const response = await fetch(apiResourceUrl(path), {
          credentials: "include",
        });
        if (!response.ok) throw Error("Copied resource is unavailable");
        const asset = await upload(
          await response.blob(),
          resource.label,
          saved.draftId,
        );
        resource.source = { kind: "upload", uploadId: asset.uploadId };
      }
      if (
        saved.draftId !== app.composerDraftId ||
        !saved.editor?.insertDocument(next, saved.anchor)
      )
        throw Error("The insertion location is no longer available");
      pickerAnchor = undefined;
    } finally {
      app.finishResourcePreparation(saved.draftId);
    }
  }
  function paste(event: ClipboardEvent): boolean {
    const custom = event.clipboardData?.getData(
      "application/x-dolores-document",
    );
    if (custom) {
      event.preventDefault();
      capture();
      try {
        void pasteFragment(JSON.parse(custom)).catch((e) =>
          app.setError(String(e)),
        );
      } catch (e) {
        app.setError(String(e));
      }
      return true;
    }
    const images = Array.from(event.clipboardData?.files ?? []).filter((f) =>
      f.type.startsWith("image/"),
    );
    if (images.length) {
      event.preventDefault();
      capture();
      void addFiles(images).catch((e) => app.setError(String(e)));
      return true;
    }
    const text = event.clipboardData?.getData("text/plain");
    if (text && new TextEncoder().encode(text).length >= 16384) {
      event.preventDefault();
      capture();
      void addFiles(
        [
          new File([text], "Pasted text.txt", {
            type: "text/plain;charset=utf-8",
          }),
        ],
        "text_attachment",
      ).catch((e) => app.setError(String(e)));
      return true;
    }
    return false;
  }
  function drop(event: DragEvent): boolean {
    const files = Array.from(event.dataTransfer?.files ?? []);
    if (!files.length) return false;
    event.preventDefault();
    capture();
    void addFiles(files).catch((e) => app.setError(String(e)));
    return true;
  }
  return { capture, addReferences, addFiles, addPaths, paste, drop };
}
