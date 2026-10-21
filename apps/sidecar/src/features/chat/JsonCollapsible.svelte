<script lang="ts">
  import { untrack } from "svelte";

  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import { JSON_DEFAULT_EXPAND_DEPTH } from "./utils";
  import { jsonPreview } from "./utils";
  import { JSON_LIST_PREVIEW_MAX } from "./utils";
  import { ChevronDown } from "@lucide/svelte";
  import { ChevronRight } from "@lucide/svelte";
  import JsonArray from "./JsonArray.svelte";
  import JsonObject from "./JsonObject.svelte";

  let {
    name,
    value,
    depth,
    keyClass,
  }: {
    name: string;
    value: unknown[] | Record<string, unknown>;
    depth: number;
    keyClass: string;
  } = $props();

  let open = $state(untrack(() => depth < JSON_DEFAULT_EXPAND_DEPTH));
  const setOpen = (update: StateUpdate<typeof open>) => {
    open = applyStateUpdate(open, update);
  };

  let isArray = $derived(Array.isArray(value));

  let count = $derived(isArray ? value.length : Object.keys(value).length);

  let countLabel = $derived(isArray ? `Array(${count})` : `Object{${count}}`);

  let summary = $derived(
    isArray || open ? countLabel : jsonPreview(value, JSON_LIST_PREVIEW_MAX),
  );
</script>

<div class="json-node">
  <button
    type="button"
    class="json-node-header"
    aria-expanded={open}
    onclick={() => setOpen((previous) => !previous)}
  >
    {#if open}<ChevronDown size={13} strokeWidth={2.1} aria-hidden="true"
      ></ChevronDown>{:else}<ChevronRight
        size={13}
        strokeWidth={2.1}
        aria-hidden="true"
      ></ChevronRight>{/if}

    <span class={keyClass}>{name}</span>

    <span class="json-node-summary">{summary}</span>
  </button>

  {#if open}<div class="json-node-children">
      {#if isArray}<JsonArray value={value as unknown[]} depth={depth + 1}
        ></JsonArray>{:else}<JsonObject
          value={value as Record<string, unknown>}
          depth={depth + 1}
        ></JsonObject>{/if}
    </div>{/if}
</div>
