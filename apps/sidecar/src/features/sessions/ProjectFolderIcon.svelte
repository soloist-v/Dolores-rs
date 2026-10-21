<script lang="ts">
  import { FolderOpen } from "@lucide/svelte";
  import { Folder } from "@lucide/svelte";

  let { expanded = false }: { expanded?: boolean } = $props();

  let Icon = $derived(expanded ? FolderOpen : Folder);
</script>

<Icon size={14} className="shrink-0 text-zinc-500" aria-hidden="true"></Icon>
