<script lang="ts">
  import type { AppTheme } from "../../app/theme";
  import JsonTree from "./JsonTree.svelte";

  let {
    label,
    value,
  }: {
    label: string;
    value: unknown;
    theme?: AppTheme;
  } = $props();
</script>

<div class="tool-info-block">
  <div class="tool-info-label">{label}</div>

  <div class="tool-json-view">
    <JsonTree {value}></JsonTree>
  </div>
</div>
