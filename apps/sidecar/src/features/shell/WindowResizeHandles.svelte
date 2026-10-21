<script lang="ts">
  import { isDesktop } from "../../platform/desktop";
  import { WINDOW_RESIZE_HANDLES } from "../../platform/windows";
  import { appWindow } from "../../platform/windows";
</script>

{#if isDesktop}<div aria-hidden="true">
    {#each WINDOW_RESIZE_HANDLES as { direction, className } (direction)}<div
        role="presentation"
        class={`fixed z-[100] ${className}`}
        onmousedown={(event) => {
          if (event.button !== 0) {
            return;
          }
          event.preventDefault();
          event.stopPropagation();
          void appWindow.startResizeDragging(direction);
        }}
      ></div>{/each}
  </div>{/if}
