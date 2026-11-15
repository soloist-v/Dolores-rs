<script lang="ts">
  import { apiResourceUrl } from "../../api/client";
  import ImageContentPart from "./ImageContentPart.svelte";
  let { metadata }: { metadata?: Record<string, unknown> | null } = $props();
  let files = $derived(
    Array.isArray(metadata?.files)
      ? metadata.files.filter(
          (file): file is { fileId: string; url: string; mediaType?: string } =>
            file != null &&
            typeof file === "object" &&
            typeof file.fileId === "string" &&
            typeof file.url === "string",
        )
      : [],
  );
</script>

{#if files.length}
  <div class="conversation-files">
    {#each files as file, index (`${file.fileId}-${index}`)}
      <ImageContentPart
        part={{
          kind: "image",
          src: apiResourceUrl(file.url),
          label: "Image",
          mediaType: file.mediaType,
          raw: file,
        }}
      />
    {/each}
  </div>
{/if}

<style>
  .conversation-files {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
    margin-block: 0.5rem;
  }
</style>
