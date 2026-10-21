<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import { Copy } from "@lucide/svelte";
  import { copyTextToClipboard } from "../../platform/browser";
  import { prettyJson } from "./utils";
  import JsonValueView from "./JsonValueView.svelte";

  let { value }: { value: unknown } = $props();

  let raw = $state(false);
  const setRaw = (update: StateUpdate<typeof raw>) => {
    raw = applyStateUpdate(raw, update);
  };
</script>

<div class="json-tree">
  <div class="json-tree-toolbar">
    <button
      type="button"
      class="json-tree-button"
      onclick={() => setRaw((previous) => !previous)}
    >
      {#if raw}{"Tree"}{:else}{"Raw"}{/if}
    </button>

    <button
      type="button"
      class="json-tree-button"
      title="Copy JSON"
      onclick={() => void copyTextToClipboard(prettyJson(value))}
    >
      <Copy size={12} strokeWidth={2} aria-hidden="true"></Copy>
      Copy</button
    >
  </div>

  {#if raw}<pre
      class="timeline-pre json-tree-raw max-h-72 overflow-auto whitespace-pre-wrap break-words text-xs leading-5">
{prettyJson(value)}
</pre>{:else}<div class="json-tree-body">
      <JsonValueView {value} depth={0}></JsonValueView>
    </div>{/if}
</div>
