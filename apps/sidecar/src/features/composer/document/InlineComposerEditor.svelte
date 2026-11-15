<script lang="ts">
  import { onMount } from "svelte";
  import {
    EditorState,
    TextSelection,
    type Command,
    type Transaction,
  } from "prosemirror-state";
  import { EditorView } from "prosemirror-view";
  import { history, undo, redo } from "prosemirror-history";
  import { keymap } from "prosemirror-keymap";
  import {
    baseKeymap,
    splitBlock,
    selectTextblockStart,
    selectTextblockEnd,
    chainCommands,
  } from "prosemirror-commands";
  import type {
    InputResource,
    UserDocument,
  } from "../../../api/contracts/inputDocument";
  import { resourceUrl, resourceText } from "../resources/content";
  import { watch } from "../../../lib/reactivity.svelte";
  import {
    schema,
    fromDocument,
    documentMapping,
    bodyPosition,
    editorPosition,
  } from "./editorModel";
  import {
    readableText,
    type ComposerEditorHandle,
    type EditorAnchor,
  } from "./model";
  let {
    document,
    draftId,
    sessionId,
    placeholder,
    disabled = false,
    onChange,
    onSelection,
    onKeyDown,
    onPaste,
    onDrop,
    onEditor,
  }: {
    document: UserDocument;
    draftId: string;
    sessionId: string | null;
    placeholder: string;
    disabled?: boolean;
    onChange: (document: UserDocument) => void;
    onSelection: (body: string, caret: number) => void;
    onKeyDown: (event: KeyboardEvent) => boolean;
    onPaste: (event: ClipboardEvent) => boolean;
    onDrop: (event: DragEvent) => boolean;
    onEditor: (handle: ComposerEditorHandle | null) => void;
  } = $props();
  let compositionEndedAt = 0;
  let container!: HTMLDivElement;
  let view: EditorView | undefined;
  const owner = Symbol("composer");
  const anchors = new Set<EditorAnchor>();
  function documentEdge(end: boolean): Command {
    return (state, dispatch) => {
      const selection = end
        ? TextSelection.atEnd(state.doc)
        : TextSelection.atStart(state.doc);
      dispatch?.(state.tr.setSelection(selection).scrollIntoView());
      return true;
    };
  }
  const documentStart = documentEdge(false);
  const documentEnd = documentEdge(true);
  function makeAnchor(from?: number, to?: number): EditorAnchor {
    const current = view!;
    const anchor = {
      owner,
      from:
        from == null
          ? current.state.selection.from
          : editorPosition(current.state.doc, from),
      to:
        to == null
          ? current.state.selection.to
          : editorPosition(current.state.doc, to),
      valid: true,
    };
    anchors.add(anchor);
    return anchor;
  }
  function apply(tr: Transaction) {
    if (!view) return;
    for (const anchor of anchors) {
      const from = tr.mapping.mapResult(anchor.from, 1),
        to = tr.mapping.mapResult(anchor.to, -1);
      if (
        (from.deletedAcross && to.deletedAcross) ||
        (anchor.from !== anchor.to && from.deleted && to.deleted)
      )
        anchor.valid = false;
      anchor.from = from.pos;
      anchor.to = Math.max(from.pos, to.pos);
    }
    view.updateState(view.state.apply(tr));
    const mapped = documentMapping(view.state.doc);
    if (tr.docChanged) onChange(mapped.document);
    onSelection(
      mapped.document.body,
      bodyPosition(view.state.doc, view.state.selection.from),
    );
  }
  function insert(resources: InputResource[], anchor = makeAnchor()): boolean {
    if (!view || anchor.owner !== owner || !anchor.valid) return false;
    const nodes = resources.map((resource) =>
      schema.nodes.reference.create({ id: crypto.randomUUID(), resource }),
    );
    let tr = view.state.tr.replaceWith(anchor.from, anchor.to, nodes);
    tr = tr.setSelection(
      TextSelection.near(
        tr.doc.resolve(
          Math.min(tr.doc.content.size, anchor.from + nodes.length),
        ),
      ),
    );
    anchors.delete(anchor);
    anchor.valid = false;
    apply(tr.scrollIntoView());
    view.focus();
    return true;
  }
  onMount(() => {
    view = new EditorView(container, {
      state: EditorState.create({
        schema,
        doc: fromDocument(document),
        plugins: [
          history(),
          keymap({
            "Shift-Enter": splitBlock,
            Home: chainCommands(selectTextblockStart, documentStart),
            End: chainCommands(selectTextblockEnd, documentEnd),
            "Mod-Home": documentStart,
            "Mod-End": documentEnd,
            "Mod-z": undo,
            "Mod-Shift-z": redo,
            "Mod-y": redo,
          }),
          keymap(baseKeymap),
        ],
      }),
      dispatchTransaction: apply,
      editable: () => !disabled,
      attributes: {
        role: "textbox",
        "aria-multiline": "true",
        "aria-label": "Message",
        "data-placeholder": placeholder,
      },
      handleKeyDown: (current, event) =>
        event.isComposing ||
        current.composing ||
        (event.key === "Enter" && Date.now() - compositionEndedAt < 80)
          ? false
          : onKeyDown(event),
      handlePaste: (_view, event) => onPaste(event),
      handleDrop: (current, event) => {
        if (!event.dataTransfer?.files.length) return false;
        const target = current.posAtCoords({
          left: event.clientX,
          top: event.clientY,
        });
        if (target)
          apply(
            current.state.tr.setSelection(
              TextSelection.near(current.state.doc.resolve(target.pos)),
            ),
          );
        return onDrop(event);
      },
      handleDOMEvents: {
        dragover: (_current, event) => {
          if (!event.dataTransfer?.types.includes("Files")) return false;
          event.preventDefault();
          return true;
        },
        compositionend: () => {
          compositionEndedAt = Date.now();
          return false;
        },
        copy: (current, event) => copy(current, event as ClipboardEvent, false),
        cut: (current, event) => copy(current, event as ClipboardEvent, true),
      },
      nodeViews: {
        reference: (node, _view, getPos) => {
          const dom = window.document.createElement("span");
          dom.className = `inline-resource inline-resource-${node.attrs.resource.kind}`;
          dom.contentEditable = "false";
          dom.dataset.inputReference = node.attrs.id;
          const resource = node.attrs.resource as InputResource;
          dom.setAttribute("aria-label", `${resource.kind}: ${resource.label}`);
          dom.draggable = true;
          if (resource.kind === "image_attachment") {
            const image = window.document.createElement("img");
            image.alt = resource.label;
            image.src = resourceUrl(resource, draftId, sessionId);
            image.draggable = false;
            dom.append(image);
          }
          const label = window.document.createElement("span");
          label.textContent = resource.label;
          dom.append(label);
          dom.title = resource.label;
          if (resource.kind === "text_attachment") {
            const toggle = window.document.createElement("button");
            toggle.type = "button";
            toggle.textContent = "Preview";
            toggle.setAttribute("aria-label", `Preview ${resource.label}`);
            const restore = window.document.createElement("button");
            restore.type = "button";
            restore.textContent = "Restore text";
            restore.setAttribute(
              "aria-label",
              `Restore ${resource.label} as text`,
            );
            const preview = window.document.createElement("pre");
            preview.hidden = true;
            preview.className = "inline-text-preview";
            let loaded: string | undefined;
            const load = async () =>
              loaded ??
              (loaded = await resourceText(resource, draftId, sessionId));
            toggle.onclick = async () => {
              try {
                preview.textContent = await load();
                preview.hidden = !preview.hidden;
              } catch (error) {
                preview.textContent = String(error);
                preview.hidden = false;
              }
            };
            restore.onclick = async () => {
              try {
                const text = await load(),
                  pos = getPos();
                if (
                  pos == null ||
                  !view ||
                  view.state.doc.nodeAt(pos)?.attrs.id !== node.attrs.id
                )
                  return;
                const parsed = fromDocument({
                  version: 1,
                  body: text
                    .replaceAll("\\", "\\\\")
                    .replaceAll("[[ref:", "\\[[ref:"),
                  resources: {},
                });
                apply(
                  view.state.tr
                    .setSelection(
                      TextSelection.create(view.state.doc, pos, pos + 1),
                    )
                    .replaceSelection(parsed.slice(1, parsed.content.size - 1))
                    .scrollIntoView(),
                );
                view.focus();
              } catch (error) {
                preview.textContent = String(error);
                preview.hidden = false;
              }
            };
            dom.append(toggle, restore, preview);
          }
          return {
            dom,
            stopEvent: (event) =>
              event.target instanceof HTMLElement &&
              !!event.target.closest("button,pre"),
          };
        },
      },
    });
    const handle: ComposerEditorHandle = {
      get value() {
        return documentMapping(view!.state.doc).document.body;
      },
      get selectionStart() {
        return bodyPosition(view!.state.doc, view!.state.selection.from);
      },
      get selectionEnd() {
        return bodyPosition(view!.state.doc, view!.state.selection.to);
      },
      focus() {
        view?.focus();
      },
      setSelectionRange(from, to) {
        if (view)
          apply(
            view.state.tr.setSelection(
              TextSelection.create(
                view.state.doc,
                editorPosition(view.state.doc, from),
                editorPosition(view.state.doc, to),
              ),
            ),
          );
      },
      anchor: makeAnchor,
      insertResources: insert,
      insertDocument(document, anchor = makeAnchor()) {
        if (!view || anchor.owner !== owner || !anchor.valid) return false;
        const parsed = fromDocument(document);
        apply(
          view.state.tr
            .setSelection(
              TextSelection.create(view.state.doc, anchor.from, anchor.to),
            )
            .replaceSelection(parsed.slice(1, parsed.content.size - 1))
            .scrollIntoView(),
        );
        anchor.valid = false;
        anchors.delete(anchor);
        view.focus();
        return true;
      },
      insertText(text, anchor = makeAnchor()) {
        if (!view || anchor.owner !== owner || !anchor.valid) return false;
        const parsed = fromDocument({
          version: 1,
          body: text.replaceAll("\\", "\\\\").replaceAll("[[ref:", "\\[[ref:"),
          resources: {},
        });
        const slice = parsed.slice(1, parsed.content.size - 1);
        apply(
          view.state.tr
            .setSelection(
              TextSelection.create(view.state.doc, anchor.from, anchor.to),
            )
            .replaceSelection(slice)
            .scrollIntoView(),
        );
        anchor.valid = false;
        anchors.delete(anchor);
        view.focus();
        return true;
      },
      deleteRange(from, to) {
        if (view)
          apply(
            view.state.tr.delete(
              editorPosition(view.state.doc, from),
              editorPosition(view.state.doc, to),
            ),
          );
        return makeAnchor(from, from);
      },
    };
    onEditor(handle);
    return () => {
      for (const anchor of anchors) anchor.valid = false;
      view?.destroy();
      view = undefined;
      onEditor(null);
    };
  });
  function copy(current: EditorView, event: ClipboardEvent, cut: boolean) {
    if (!event.clipboardData || current.state.selection.empty) return false;
    const slice = current.state.selection.content();
    const content = schema.nodes.doc.create(
      null,
      slice.content.firstChild?.isInline
        ? schema.nodes.paragraph.create(null, slice.content)
        : slice.content,
    );
    let fragment: UserDocument;
    try {
      fragment = documentMapping(content).document;
    } catch {
      return false;
    }
    event.clipboardData.setData("text/plain", readableText(fragment));
    event.clipboardData.setData(
      "application/x-dolores-document",
      JSON.stringify({ document: fragment, draftId, sessionId }),
    );
    event.preventDefault();
    if (cut) apply(current.state.tr.deleteSelection().scrollIntoView());
    return true;
  }
  watch(
    () => [document, disabled, placeholder],
    () => {
      if (!view) return;
      view.setProps({
        editable: () => !disabled,
        attributes: {
          role: "textbox",
          "aria-multiline": "true",
          "aria-label": "Message",
          "data-placeholder": placeholder,
        },
      });
      const current = documentMapping(view.state.doc).document;
      if (JSON.stringify(current) !== JSON.stringify(document)) {
        const tr = view.state.tr
          .replaceWith(
            0,
            view.state.doc.content.size,
            fromDocument(document).content,
          )
          .setMeta("addToHistory", false);
        apply(tr);
      }
    },
  );
</script>

<div class="inline-composer-editor" bind:this={container}></div>

<style>
  :global(.inline-composer-editor .ProseMirror) {
    min-height: 64px;
    max-height: 240px;
    overflow-y: auto;
    padding: 8px 12px;
    outline: none;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    user-select: text;
    -webkit-user-select: text;
  }
  :global(.inline-composer-editor .ProseMirror p) {
    margin: 0;
    min-height: 1.5em;
  }
  :global(
    .inline-composer-editor
      .ProseMirror:has(p:only-child > br:only-child)::before
  ) {
    content: attr(data-placeholder);
    color: var(--text-muted, #888);
    position: absolute;
    pointer-events: none;
  }
  :global(.inline-resource) {
    display: inline-flex;
    align-items: center;
    vertical-align: middle;
    gap: 4px;
    border: 1px solid var(--border-color, #555);
    border-radius: 6px;
    background: var(--surface-color, #242424);
    padding: 2px 6px;
    max-width: 100%;
    font-size: 0.85em;
    user-select: all;
  }
  :global(.inline-resource-text_attachment) {
    flex-wrap: wrap;
  }
  :global(.inline-text-preview) {
    flex-basis: 100%;
    max-height: 220px;
    overflow: auto;
    white-space: pre-wrap;
    user-select: text;
    max-width: 100%;
  }
  :global(.inline-resource button) {
    padding: 0 4px;
    text-decoration: underline;
  }
  :global(.inline-resource img) {
    max-width: 120px;
    max-height: 90px;
    object-fit: contain;
    border-radius: 4px;
  }
  :global(.inline-resource.ProseMirror-selectednode) {
    outline: 2px solid #3b82f6;
  }
</style>
