<script lang="ts">
  let { value }: { value: unknown } = $props();
</script>

{#if value === null || value === undefined}<span
    class="json-scalar json-scalar-null">null</span
  >{:else}{#if typeof value === "boolean"}<span
      class="json-scalar json-scalar-bool">{String(value)}</span
    >{:else}{#if typeof value === "number"}<span
        class="json-scalar json-scalar-number">{String(value)}</span
      >{:else}{#if typeof value === "string"}{#if value === ""}<span
            class="json-scalar json-scalar-empty">(empty)</span
          >{:else}<span class="json-scalar json-scalar-string">{value}</span
          >{/if}{:else}<span class="json-scalar">{String(value)}</span
        >{/if}{/if}{/if}{/if}
