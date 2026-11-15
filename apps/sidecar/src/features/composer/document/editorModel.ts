import { Schema, type Node as PMNode } from "prosemirror-model";
import type {
  InputResource,
  UserDocument,
} from "../../../api/contracts/inputDocument";
import { emptyDocument, escapeText, marker, scan } from "./model.ts";
export const schema = new Schema({
  nodes: {
    doc: { content: "paragraph+" },
    paragraph: {
      content: "inline*",
      group: "block",
      toDOM: () => ["p", 0],
      parseDOM: [{ tag: "p" }],
    },
    text: { group: "inline" },
    reference: {
      inline: true,
      group: "inline",
      atom: true,
      selectable: true,
      draggable: true,
      attrs: { id: {}, resource: {} },
      toDOM: (node) => [
        "span",
        { "data-input-reference": node.attrs.id, contenteditable: "false" },
        (node.attrs.resource as InputResource).label,
      ],
    },
  },
});
export function fromDocument(document: UserDocument): PMNode {
  const paragraphs: PMNode[] = [];
  let nodes: PMNode[] = [];
  for (const token of scan(document.body)) {
    if (token.kind === "reference") {
      const resource = document.resources[token.id];
      if (!Object.hasOwn(document.resources, token.id) || !resource)
        throw Error(`Missing resource ${token.id}`);
      nodes.push(schema.nodes.reference.create({ id: token.id, resource }));
    } else {
      const lines = token.text.split("\n");
      for (let i = 0; i < lines.length; i++) {
        if (i) {
          paragraphs.push(schema.nodes.paragraph.create(null, nodes));
          nodes = [];
        }
        if (lines[i]) nodes.push(schema.text(lines[i]));
      }
    }
  }
  paragraphs.push(schema.nodes.paragraph.create(null, nodes));
  return schema.nodes.doc.create(null, paragraphs);
}
export function documentMapping(doc: PMNode): {
  document: UserDocument;
  positions: { body: number; editor: number }[];
} {
  const document = emptyDocument();
  const positions: { body: number; editor: number }[] = [];
  doc.forEach((paragraph, offset, index) => {
    if (index) document.body += "\n";
    positions.push({ body: document.body.length, editor: offset + 1 });
    paragraph.forEach((node, childOffset) => {
      const start = offset + 1 + childOffset;
      positions.push({ body: document.body.length, editor: start });
      if (node.type.name === "reference") {
        const id = node.attrs.id as string;
        Object.defineProperty(document.resources, id, {
          value: node.attrs.resource,
          enumerable: true,
          writable: true,
          configurable: true,
        });
        document.body += marker(id);
        positions.push({ body: document.body.length, editor: start + 1 });
      } else {
        const text = node.text ?? "";
        // Escape reserved prefixes as a unit, while recording UTF-16 positions.
        for (let i = 0; i < text.length; i++) {
          if (text.slice(i).startsWith("[[ref:")) document.body += "\\";
          document.body += text[i] === "\\" ? "\\\\" : text[i];
          positions.push({ body: document.body.length, editor: start + i + 1 });
        }
      }
    });
  });
  return { document, positions };
}
export function editorPosition(doc: PMNode, body: number): number {
  const positions = documentMapping(doc).positions;
  return (
    positions.find((p) => p.body >= body)?.editor ??
    Math.max(1, doc.content.size - 1)
  );
}
export function bodyPosition(doc: PMNode, pos: number): number {
  const map = documentMapping(doc);
  return (
    map.positions.find((p) => p.editor >= pos)?.body ?? map.document.body.length
  );
}
export function remapDocument(document: UserDocument): UserDocument {
  const next = emptyDocument();
  const ids = new Map<string, string>();
  for (const token of scan(document.body)) {
    if (token.kind === "text") {
      next.body += escapeText(token.text);
      continue;
    }
    let id = ids.get(token.id);
    if (!id) {
      id = crypto.randomUUID();
      ids.set(token.id, id);
      next.resources[id] = document.resources[token.id];
    }
    next.body += marker(id);
  }
  return next;
}
