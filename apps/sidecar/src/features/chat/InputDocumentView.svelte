<script lang="ts">
  import type {
    UserDocument,
    InputResource,
  } from "../../api/contracts/inputDocument";
  import { scan } from "../composer/document/model";
  import { apiResourceUrl } from "../../api/client";
  import ImageViewerModal from "./ImageViewerModal.svelte";
  let { document, sessionId }: { document: UserDocument; sessionId: string } =
    $props();
  let viewer = $state<{ src: string; label: string } | null>(null);
  let texts = $state<Record<string, string>>({});
  let errors = $state<Record<string, string>>({});
  const tokens = $derived(scan(document.body));
  function url(resource: InputResource) {
    return "source" in resource && resource.source.kind === "owned_file"
      ? apiResourceUrl(
          `/api/sessions/${encodeURIComponent(sessionId)}/files/${resource.source.fileId}`,
        )
      : "";
  }
  async function openText(id: string, resource: InputResource) {
    if (id in texts) {
      const next = { ...texts };
      delete next[id];
      texts = next;
      return;
    }
    try {
      const response = await fetch(url(resource), { credentials: "include" });
      if (!response.ok) throw Error(await response.text());
      texts = { ...texts, [id]: await response.text() };
    } catch (e) {
      errors = { ...errors, [id]: String(e) };
    }
  }
</script>

<div class="input-document whitespace-pre-wrap break-words">
  {#each tokens as token, index (index)}
    {#if token.kind === "text"}{token.text}{:else}{@const resource =
        document.resources[token.id]}
      {#if resource?.kind === "image_attachment"}<button
          type="button"
          class="inline-resource-image inline-block align-middle"
          onclick={() =>
            (viewer = { src: url(resource), label: resource.label })}
          ><img
            src={url(resource)}
            alt={resource.label}
            loading="lazy"
            class="max-h-40 max-w-52 rounded"
          /></button
        >
      {:else if resource?.kind === "text_attachment"}<span
          class="inline-block align-middle"
          ><button
            type="button"
            class="rounded border px-2 py-1 text-xs"
            onclick={() => openText(token.id, resource)}
            >📄 {resource.label} {token.id in texts ? "▴" : "▾"}</button
          >{#if token.id in texts}<pre
              class="max-h-72 overflow-auto rounded border p-2 text-xs">{texts[
                token.id
              ]}</pre>{/if}{#if errors[token.id]}<span>{errors[token.id]}</span
            >{/if}</span
        >
      {:else if resource}<span
          class="inline-resource-reference inline-block rounded border px-1 align-baseline text-xs"
          title={JSON.stringify(resource)}
          >{resource.kind === "conversation_reference"
            ? "💬"
            : resource.kind === "directory_reference"
              ? "📁"
              : "📄"}
          {resource.label}</span
        >
      {:else}<span>[Missing resource: {token.id}]</span>{/if}
    {/if}
  {/each}
</div>
{#if viewer}<ImageViewerModal
    src={viewer.src}
    label={viewer.label}
    onClose={() => (viewer = null)}
  />{/if}
