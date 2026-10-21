<script lang="ts">
  import JsonProperty from "./JsonProperty.svelte";

  let { value, depth }: { value: unknown[]; depth: number } = $props();
</script>

{#if value.length === 0}<div class="json-empty">[ ]</div>{:else}<div
    class="json-branch"
  >
    {#each value as child, index (index)}<div class="json-pair">
        <JsonProperty name={String(index)} value={child} {depth} isIndex
        ></JsonProperty>
      </div>{/each}
  </div>{/if}
