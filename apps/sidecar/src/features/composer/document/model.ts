import type {
  InputResource,
  UserDocument,
} from "../../../api/contracts/inputDocument";
export type DocumentToken =
  { kind: "text"; text: string } | { kind: "reference"; id: string };
export const emptyDocument = (): UserDocument => ({
  version: 1,
  body: "",
  resources: {},
});
export const escapeText = (text: string) =>
  text.replaceAll("\\", "\\\\").replaceAll("[[ref:", "\\[[ref:");
export function scan(body: string): DocumentToken[] {
  const result: DocumentToken[] = [];
  let text = "";
  let i = 0;
  while (i < body.length) {
    const rest = body.slice(i);
    if (rest.startsWith("\\\\") || rest.startsWith("\\[")) {
      text += rest[1];
      i += 2;
      continue;
    }
    if (rest.startsWith("[[ref:")) {
      const end = rest.indexOf("]]", 6);
      if (end < 0) throw Error("Unclosed resource marker");
      const id = rest.slice(6, end);
      if (!/^[A-Za-z0-9_-]{1,64}$/.test(id))
        throw Error("Invalid resource marker ID");
      if (text) result.push({ kind: "text", text });
      text = "";
      result.push({ kind: "reference", id });
      i += end + 2;
      continue;
    }
    const ch = String.fromCodePoint(body.codePointAt(i)!);
    text += ch;
    i += ch.length;
  }
  if (text) result.push({ kind: "text", text });
  return result;
}
export function normalizeDocument(document: UserDocument): UserDocument {
  const resources: Record<string, InputResource> = {};
  let count = 0;
  for (const token of scan(document.body))
    if (token.kind === "reference") {
      if (!Object.hasOwn(document.resources, token.id))
        throw Error(`Missing resource ${token.id}`);
      Object.defineProperty(resources, token.id, {
        value: document.resources[token.id],
        enumerable: true,
        writable: true,
        configurable: true,
      });
      if (++count > 128) throw Error("Too many resource occurrences");
    }
  if (Object.keys(resources).length > 32)
    throw Error("At most 32 resources are allowed");
  return { version: 1, body: document.body, resources };
}
export const hasDocumentContent = (document: UserDocument) =>
  scan(document.body).some(
    (token) => token.kind === "reference" || token.text.trim().length > 0,
  );
export function readableText(document: UserDocument): string {
  return scan(document.body)
    .map((token) =>
      token.kind === "text"
        ? token.text
        : `[${document.resources[token.id]?.label ?? token.id}]`,
    )
    .join("");
}
export const marker = (id: string) => `[[ref:${id}]]`;
export type EditorAnchor = {
  owner: symbol;
  from: number;
  to: number;
  valid: boolean;
};
export interface ComposerEditorHandle {
  value: string;
  selectionStart: number;
  selectionEnd: number;
  focus(): void;
  setSelectionRange(from: number, to: number): void;
  anchor(from?: number, to?: number): EditorAnchor;
  insertResources(resources: InputResource[], anchor?: EditorAnchor): boolean;
  insertDocument(document: UserDocument, anchor?: EditorAnchor): boolean;
  insertText(text: string, anchor?: EditorAnchor): boolean;
  deleteRange(from: number, to: number): EditorAnchor;
}
