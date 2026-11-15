import { apiResourceUrl } from "../../../api/client";
import type { InputResource } from "../../../api/contracts/inputDocument";
export function resourceUrl(
  resource: InputResource,
  draftId: string,
  sessionId: string | null,
): string {
  if (!("source" in resource)) return "";
  const source = resource.source;
  return source.kind === "upload"
    ? apiResourceUrl(
        `/api/input_resources/${encodeURIComponent(source.uploadId)}?draftId=${encodeURIComponent(draftId)}`,
      )
    : source.kind === "owned_file" && sessionId
      ? apiResourceUrl(
          `/api/sessions/${encodeURIComponent(sessionId)}/files/${source.fileId}`,
        )
      : "";
}
export async function resourceText(
  resource: InputResource,
  draftId: string,
  sessionId: string | null,
): Promise<string> {
  const response = await fetch(resourceUrl(resource, draftId, sessionId), {
    credentials: "include",
  });
  if (!response.ok) throw Error("Text resource is unavailable");
  return response.text();
}
