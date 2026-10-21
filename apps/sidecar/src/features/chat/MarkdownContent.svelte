<script lang="ts">
  import { markdownUrl } from "../../lib/markdownUrl";
  import Markdown from "svelte-exmarkdown";
  import MarkdownCodeBlock from "./MarkdownCodeBlock.svelte";
  import SelectionContextMenu from "./SelectionContextMenu.svelte";
  import type { MouseEventFor } from "../../lib/dom";
  import {
    markdownRemarkPlugins,
    markdownRehypePlugins,
    prepareMarkdownMath,
  } from "../../app/markdownMath";
  import { openMarkdownLink } from "../../platform/browser";
  import "katex/dist/katex.min.css";
  let { value, muted = false }: { value: string; muted?: boolean } = $props();
  let selectionMenu = $state<{ x: number; y: number; text: string } | null>(
    null,
  );

  function openSelectionMenu(event: MouseEventFor) {
    event.preventDefault();
    event.stopPropagation();
    selectionMenu = null;
    const selection = window.getSelection();
    if (!selection || selection.isCollapsed || !selection.rangeCount) return;
    if (!selection.getRangeAt(0).intersectsNode(event.currentTarget)) return;
    const text = selection.toString();
    if (text.trim()) {
      selectionMenu = { x: event.clientX, y: event.clientY, text };
    }
  }
  const plugins = [
    ...markdownRemarkPlugins.map((remarkPlugin) => ({ remarkPlugin })),
    ...markdownRehypePlugins.map((rehypePlugin) => ({ rehypePlugin })),
  ];
</script>

<div
  role="presentation"
  class={muted ? "markdown-content is-muted" : "markdown-content"}
  oncontextmenu={openSelectionMenu}
>
  <Markdown md={prepareMarkdownMath(value)} {plugins}>
    {#snippet a({ href, children })}{@const link = markdownUrl(href)}
      <a
        href={link}
        rel="noreferrer"
        target="_blank"
        onclick={(event) => {
          event.preventDefault();
          if (link) void openMarkdownLink(link);
        }}>{@render children?.()}</a
      >
    {/snippet}
    {#snippet pre({ children })}<MarkdownCodeBlock {children} />{/snippet}
  </Markdown>
</div>

{#if selectionMenu}<SelectionContextMenu
    menu={selectionMenu}
    onClose={() => (selectionMenu = null)}
  />{/if}
