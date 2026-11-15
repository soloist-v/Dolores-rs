<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { UserContentRenderPart } from "../../api/contracts/chat";
  import AttachmentPlaceholder from "./AttachmentPlaceholder.svelte";
  import { Image } from "@lucide/svelte";
  import MediaCaption from "./MediaCaption.svelte";
  import ImageItemContextMenu from "./ImageItemContextMenu.svelte";
  import { copyImageToClipboard } from "../../platform/browser";
  import ImageViewerModal from "./ImageViewerModal.svelte";
  import { watch } from "../../lib/reactivity.svelte";

  let {
    part,
  }: {
    part: Extract<UserContentRenderPart, { kind: "image" }>;
  } = $props();

  let menu = $state<{ x: number; y: number } | null>(null);
  const setMenu = (update: StateUpdate<typeof menu>) => {
    menu = applyStateUpdate(menu, update);
  };

  let viewerOpen = $state(false);
  const setViewerOpen = (update: StateUpdate<typeof viewerOpen>) => {
    viewerOpen = applyStateUpdate(viewerOpen, update);
  };

  let imageRef: { current: HTMLImageElement | null } = { current: null };

  watch(
    () => [menu],
    () => {
      if (!menu) {
        return;
      }
      function closeMenu() {
        setMenu(null);
      }
      window.addEventListener("mousedown", closeMenu);
      window.addEventListener("keydown", closeMenu);
      return () => {
        window.removeEventListener("mousedown", closeMenu);
        window.removeEventListener("keydown", closeMenu);
      };
    },
  );
</script>

<div class="user-media-block">
  {#if part.src}<button
      type="button"
      class="user-image-button"
      title="View image"
      onclick={() => setViewerOpen(true)}
      oncontextmenu={(event) => {
        event.preventDefault();
        event.stopPropagation();
        setMenu({ x: event.clientX, y: event.clientY });
      }}
    >
      <img
        bind:this={imageRef.current}
        class="user-image-preview"
        loading="lazy"
        src={part.src}
        alt={part.label}
      />
    </button>{:else}<div
      role="presentation"
      oncontextmenu={(event) => {
        event.preventDefault();
        event.stopPropagation();
        setMenu({ x: event.clientX, y: event.clientY });
      }}
    >
      <AttachmentPlaceholder label={part.label}
        >{#snippet icon()}<Image size={15}
          ></Image>{/snippet}</AttachmentPlaceholder
      >
    </div>{/if}

  <MediaCaption label={part.label} mediaType={part.mediaType}></MediaCaption>

  {#if menu}<ImageItemContextMenu
      {menu}
      canCopyImage={Boolean(part.src)}
      copyImage={() => {
        setMenu(null);
        if (part.src) {
          void copyImageToClipboard(part.src, imageRef.current).catch(
            (caught) => {
              console.warn("failed to copy image", caught);
            },
          );
        }
      }}
    ></ImageItemContextMenu>{/if}

  {#if viewerOpen && part.src}<ImageViewerModal
      src={part.src}
      label={part.label}
      onClose={() => setViewerOpen(false)}
    ></ImageViewerModal>{/if}
</div>
