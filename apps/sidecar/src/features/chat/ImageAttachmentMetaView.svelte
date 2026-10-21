<script lang="ts">
  import type { ImageAttachmentMeta } from "../../api/contracts/composer";
  import { Image } from "@lucide/svelte";

  let { meta }: { meta: ImageAttachmentMeta } = $props();

  let title = $derived(meta.label || meta.description || "Image attachment");

  let subtitle = $derived(
    [meta.mime, meta.sourceKind, meta.origin].filter(Boolean).join(" · "),
  );
</script>

<div class="user-image-meta" title={meta.source}>
  <Image size={14} aria-hidden="true"></Image>

  <span class="min-w-0 flex-1 truncate">{title}</span>

  {#if subtitle}<span class="user-attachment-type">{subtitle}</span>{/if}
</div>
