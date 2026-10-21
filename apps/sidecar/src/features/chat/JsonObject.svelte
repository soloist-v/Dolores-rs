<script lang="ts">
  import JsonProperty from "./JsonProperty.svelte";

  let { value, depth }: { value: Record<string, unknown>; depth: number } =
    $props();

  let entries = $derived(Object.entries(value));
</script>

{#if entries.length === 0}<div class="json-empty">{"{ }"}</div>{:else}<div
    class="json-branch"
  >
    {#each entries as [key, child] (key)}<div class="json-pair">
        <JsonProperty name={key} value={child} {depth}></JsonProperty>
      </div>{/each}
  </div>{/if}
