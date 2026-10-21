<script lang="ts">
  import { isRecord } from "../../lib/format";
  import JsonCollapsible from "./JsonCollapsible.svelte";
  import { JSON_INLINE_VALUE_MAX } from "./utils";
  import JsonScalar from "./JsonScalar.svelte";

  let {
    name,
    value,
    depth,
    isIndex = false,
  }: {
    name: string;
    value: unknown;
    depth: number;
    isIndex?: boolean;
  } = $props();

  let keyClass = $derived(isIndex ? "json-key json-key-index" : "json-key");
</script>

{#if Array.isArray(value) || isRecord(value)}<JsonCollapsible
    {name}
    {value}
    {depth}
    {keyClass}

  ></JsonCollapsible>{:else}{#if typeof value === "string" && (value.includes("\n") || value.length > JSON_INLINE_VALUE_MAX)}<div
      class="json-row json-row-block"
    >
      <span class={keyClass}>{name}</span>

      <pre class="json-string-block">{value}</pre>
    </div>{:else}<div class="json-row json-row-inline">
      <span class={keyClass}>{name}</span>

      <JsonScalar {value}></JsonScalar>
    </div>{/if}{/if}
