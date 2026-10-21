<script lang="ts">
  import type { UserContentRenderPart } from "../../api/contracts/chat";
  import ImageAttachmentMetaView from "./ImageAttachmentMetaView.svelte";
  import ImageContentPart from "./ImageContentPart.svelte";
  import AttachmentPlaceholder from "./AttachmentPlaceholder.svelte";
  import { File } from "@lucide/svelte";
  import MediaCaption from "./MediaCaption.svelte";
  import { openMarkdownLink } from "../../platform/browser";

  let { part }: { part: UserContentRenderPart } = $props();
</script>

{#if part.kind === "text"}{#if part.imageMeta}<ImageAttachmentMetaView
      meta={part.imageMeta}
    ></ImageAttachmentMetaView>{:else}<pre
      class="timeline-user-pre whitespace-pre-wrap break-words text-xs leading-5">
{part.text || "(无内容)"}
</pre>{/if}{:else}{#if part.kind === "image"}<ImageContentPart {part}
    ></ImageContentPart>{:else}{#if part.kind === "audio"}<div
        class="user-media-block"
      >
        {#if part.src}<audio class="user-media-control" controls src={part.src}
          ></audio>{/if}

        <AttachmentPlaceholder label={part.label}
          >{#snippet icon()}<File size={15}
            ></File>{/snippet}</AttachmentPlaceholder
        >
      </div>{:else}{#if part.kind === "video"}<div class="user-media-block">
          {#if part.src}<!-- svelte-ignore a11y_media_has_caption (User attachments do not provide a captions track.) -->
            <video class="user-video-preview" controls src={part.src}
            ></video>{/if}

          <MediaCaption label={part.label} mediaType={part.mediaType}
          ></MediaCaption>
        </div>{:else}{#if part.kind === "document"}{#if part.text}<pre
              class="timeline-user-pre whitespace-pre-wrap break-words text-xs leading-5">
{part.text}
</pre>{:else}<button
              type="button"
              class="user-attachment-card"
              title={part.src ?? part.label}
              onclick={() => {
                if (part.src) {
                  void openMarkdownLink(part.src);
                }
              }}
            >
              <File size={15} aria-hidden="true"></File>

              <span class="min-w-0 flex-1 truncate text-left">{part.label}</span
              >

              {#if part.mediaType}<span class="user-attachment-type"
                  >{part.mediaType}</span
                >{/if}
            </button>{/if}{:else}<div class="user-unknown-part">
            <div class="user-unknown-label">{part.label}</div>

            <pre
              class="timeline-user-pre whitespace-pre-wrap break-words text-xs leading-5">
{part.text}
</pre>
          </div>{/if}{/if}{/if}{/if}{/if}
