<script lang="ts">
  import type { AppTheme } from "../../app/theme";
  import { parseJsonValue } from "./utils";
  import ToolJsonBlock from "./ToolJsonBlock.svelte";
  import ToolTextBlock from "./ToolTextBlock.svelte";

  let { value, theme }: { value: string; theme: AppTheme } = $props();

  let parsed = $derived(parseJsonValue(value));
</script>

{#if parsed != null}<ToolJsonBlock label="Result" value={parsed} {theme}
  ></ToolJsonBlock>{:else}<ToolTextBlock label="Result" {value}
  ></ToolTextBlock>{/if}
