<script lang="ts">
  import { Terminal, Code2, FolderOpen, Square } from "@lucide/svelte";
  import { workspaceIconCatalog } from "../../lib/icons.svelte";
  let { icon, size }: { icon: string; size: number } = $props();
  let customIcon = $derived(
    workspaceIconCatalog().find((entry) => entry.value === icon),
  );
  let Icon = $derived(
    icon === "terminal" || icon === "linux"
      ? Terminal
      : icon === "code"
        ? Code2
        : icon === "folder"
          ? FolderOpen
          : Square,
  );
</script>

{#if customIcon}<img
    src={customIcon.dataUrl}
    class="workspace-opener-custom-icon"
    style={`width:${size}px;height:${size}px`}
    alt=""
    aria-hidden="true"
  />{:else}<Icon {size} aria-hidden="true" />{/if}
