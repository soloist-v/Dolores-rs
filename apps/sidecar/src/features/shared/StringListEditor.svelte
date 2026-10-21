<script lang="ts">
  import { X } from "@lucide/svelte";
  import { Plus } from "@lucide/svelte";

  let {
    addLabel,
    label,
    onChange,
    options,
    value,
  }: {
    addLabel: string;
    label: string;
    onChange: (value: string[]) => void;
    options?: string[];
    value: string[];
  } = $props();

  function updateItem(index: number, next: string) {
    onChange(
      value.map((item, itemIndex) => (itemIndex === index ? next : item)),
    );
  }

  function removeItem(index: number) {
    onChange(value.filter((_, itemIndex) => itemIndex !== index));
  }
</script>

<div>
  <div class="mb-1 text-[11px] uppercase tracking-wide text-zinc-500">
    {label}
  </div>

  <div class="space-y-1">
    {#if value.length === 0}<div
        class="rounded border border-dashed border-zinc-800 px-3 py-3 text-center text-xs text-zinc-500"
      >
        No items
      </div>{:else}{#each value as item, index (index)}<div
          class="grid grid-cols-[minmax(0,1fr)_auto] gap-2"
        >
          {#if options && options.length > 0}<select
              class="h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
              value={item}
              onchange={(event) => updateItem(index, event.currentTarget.value)}
            >
              <option value="">Select...</option>

              {#each options as option (option)}<option value={option}>
                  {option}
                </option>{/each}
            </select>{:else}<input
              class="h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
              value={item}
              oninput={(event) => updateItem(index, event.currentTarget.value)}
            />{/if}

          <button
            type="button"
            class="grid size-8 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800"
            title="Remove item"
            aria-label="Remove item"
            onclick={() => removeItem(index)}
          >
            <X size={14} aria-hidden="true"></X>
          </button>
        </div>{/each}{/if}

    <button
      type="button"
      class="flex h-8 items-center gap-1 rounded border border-zinc-700 px-2 text-xs text-zinc-300 hover:bg-zinc-800"
      onclick={() => onChange([...value, ""])}
    >
      <Plus size={13} aria-hidden="true"></Plus>

      {addLabel}
    </button>
  </div>
</div>
