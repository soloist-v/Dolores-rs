import test from "node:test";
import assert from "node:assert/strict";
import { scan, escapeText, normalizeDocument, readableText } from "./model.ts";
import {
  fromDocument,
  documentMapping,
  editorPosition,
  bodyPosition,
  remapDocument,
} from "./editorModel.ts";
import { EditorState, TextSelection } from "prosemirror-state";
import { history, undo, redo } from "prosemirror-history";
const resource = {
  kind: "file_reference",
  label: "main.rs",
  source: { kind: "host_path", hostId: "host", path: "/src/main.rs" },
};
test("literal text is lossless including escaped marker text, Unicode and CRLF", () => {
  for (const text of [
    "文字🙂\\path\r\n[[ref:r1]]",
    "[[ref:unfinished",
    "\\\\[[ref:r1]]",
    "a\n\nb",
  ]) {
    const document = { version: 1, body: escapeText(text), resources: {} };
    assert.equal(
      scan(document.body)
        .map((t) => t.text)
        .join(""),
      text,
    );
    assert.deepEqual(
      documentMapping(fromDocument(document)).document,
      document,
    );
  }
});
test("marker order and repeated resource identities survive editor roundtrip", () => {
  const document = {
    version: 1,
    body: "甲[[ref:r1]]🙂\n[[ref:r1]]乙",
    resources: { r1: resource },
  };
  const node = fromDocument(document);
  assert.deepEqual(documentMapping(node).document, document);
  for (const offset of [0, 1, 11, 13, document.body.length]) {
    const position = editorPosition(node, offset);
    assert.ok(position >= 1 && position < node.content.size);
  }
  assert.equal(readableText(document), "甲[main.rs]🙂\n[main.rs]乙");
  const remapped = remapDocument(document);
  assert.equal(Object.keys(remapped.resources).length, 1);
  assert.notEqual(Object.keys(remapped.resources)[0], "r1");
  assert.equal(readableText(remapped), readableText(document));
});
test("deleting the last resource can be undone with its full binding", () => {
  const document = {
    version: 1,
    body: "A[[ref:r1]]B",
    resources: { r1: resource },
  };
  let state = EditorState.create({
    doc: fromDocument(document),
    plugins: [history()],
  });
  const from = editorPosition(state.doc, 1);
  state = state.apply(state.tr.delete(from, from + 1));
  assert.deepEqual(documentMapping(state.doc).document, {
    version: 1,
    body: "AB",
    resources: {},
  });
  assert.ok(
    undo(state, (tr) => {
      state = state.apply(tr);
    }),
  );
  assert.deepEqual(documentMapping(state.doc).document, document);
  assert.ok(
    redo(state, (tr) => {
      state = state.apply(tr);
    }),
  );
  assert.equal(documentMapping(state.doc).document.body, "AB");
});
test("unknown markers and orphan bindings cannot be submitted", () => {
  assert.throws(
    () =>
      normalizeDocument({ version: 1, body: "[[ref:nope]]", resources: {} }),
    /Missing/,
  );
  assert.deepEqual(
    normalizeDocument({
      version: 1,
      body: "literal",
      resources: { r1: resource },
    }).resources,
    {},
  );
  assert.throws(() => scan("[[ref:bad id]]"), /Invalid/);
});

test("shared Rust and TypeScript protocol fixtures agree", async () => {
  const { readFile } = await import("node:fs/promises");
  const fixtures = JSON.parse(
    await readFile(
      new URL(
        "../../../../../../tests/fixtures/input_documents.json",
        import.meta.url,
      ),
      "utf8",
    ),
  );
  for (const fixture of fixtures) {
    if (fixture.invalid) {
      assert.throws(() => scan(fixture.body));
      continue;
    }
    const tokens = scan(fixture.body);
    if ("text" in fixture)
      assert.deepEqual(tokens, [{ kind: "text", text: fixture.text }]);
    if ("ids" in fixture)
      assert.deepEqual(
        tokens.filter((t) => t.kind === "reference").map((t) => t.id),
        fixture.ids,
      );
  }
});

test("all protocol IDs are literal keys, including object prototype names", () => {
  const document = {
    version: 1,
    body: "[[ref:__proto__]]",
    resources: JSON.parse(JSON.stringify({ ["__proto__"]: resource })),
  };
  assert.deepEqual(documentMapping(fromDocument(document)).document, document);
  assert.deepEqual(normalizeDocument(document), document);
  assert.throws(
    () =>
      normalizeDocument({
        version: 1,
        body: "[[ref:constructor]]",
        resources: {},
      }),
    /Missing/,
  );
});
