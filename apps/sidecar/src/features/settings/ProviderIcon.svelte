<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import { Server } from "@lucide/svelte";

  let { iconDataUrl }: { iconDataUrl: string | null } = $props();

  let failedIcon = $state<string | null>(null);
  const setFailedIcon = (update: StateUpdate<typeof failedIcon>) => {
    failedIcon = applyStateUpdate(failedIcon, update);
  };

  let showImage = $derived(iconDataUrl != null && failedIcon !== iconDataUrl);
</script>

<span
  class="provider-icon grid size-7 shrink-0 place-items-center overflow-hidden rounded border border-zinc-800 bg-zinc-900/70 text-zinc-400"
  aria-hidden="true"
>
  {#if showImage}<img
      src={iconDataUrl}
      alt=""
      class="size-full object-contain p-0.5"
      onerror={() => setFailedIcon(iconDataUrl)}
    />{:else}<Server size={15} aria-hidden="true"></Server>{/if}
</span>
