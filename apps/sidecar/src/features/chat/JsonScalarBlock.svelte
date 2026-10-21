<script lang="ts">
  import { JSON_INLINE_VALUE_MAX } from "./utils";
  import JsonScalar from "./JsonScalar.svelte";

  let { value }: { value: unknown } = $props();
</script>

{#if typeof value === "string" && (value.includes("\n") || value.length > JSON_INLINE_VALUE_MAX)}<pre
    class="json-string-block">{value}</pre>{:else}<div
    class="json-row json-row-inline"
  >
    <JsonScalar {value}></JsonScalar>
  </div>{/if}
