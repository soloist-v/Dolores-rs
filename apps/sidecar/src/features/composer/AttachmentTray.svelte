<script lang="ts">
  import type { ComposerAttachment } from "../../api/contracts/composer";
  import { Image } from "@lucide/svelte";
  import { File } from "@lucide/svelte";
  import { X } from "@lucide/svelte";

  let {
    attachments,
    removeAttachment,
  }: {
    attachments: ComposerAttachment[];
    removeAttachment: (id: string) => void;
  } = $props();
</script>

{#if attachments.length === 0}{:else}<div class="attachment-tray">
    {#each attachments as attachment (attachment.id)}<div
        class={attachment.previewUrl
          ? "attachment-pill has-preview"
          : "attachment-pill"}
        title={attachment.path || attachment.label}
      >
        {#if attachment.previewUrl}<img
            src={attachment.previewUrl}
            alt=""
            class="attachment-preview"
          />{:else}{#if attachment.kind === "image"}<Image
              size={13}
              aria-hidden="true"
            ></Image>{:else}<File size={13} aria-hidden="true"></File>{/if}{/if}

        <span>{attachment.label}</span>

        <button
          type="button"
          title="Remove attachment"
          aria-label={`Remove ${attachment.label}`}
          onclick={() => removeAttachment(attachment.id)}
        >
          <X size={12} aria-hidden="true"></X>
        </button>
      </div>{/each}
  </div>{/if}
