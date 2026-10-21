<script lang="ts">
  import JsonArray from "./JsonArray.svelte";
  import { isRecord } from "../../lib/format";
  import JsonObject from "./JsonObject.svelte";
  import JsonScalarBlock from "./JsonScalarBlock.svelte";

  let { value, depth }: { value: unknown; depth: number } = $props();
</script>

{#if Array.isArray(value)}<JsonArray {value} {depth}
  ></JsonArray>{:else}{#if isRecord(value)}<JsonObject {value} {depth}
    ></JsonObject>{:else}<JsonScalarBlock {value}></JsonScalarBlock>{/if}{/if}
