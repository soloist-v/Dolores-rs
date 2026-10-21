<script lang="ts">
  import type { ComposerMentionOption } from "../../api/contracts/composer";
  import ComposerContextOptionIcon from "./ComposerContextOptionIcon.svelte";

  let {
    activeIndex,
    onActiveIndexChange,
    onSelect,
    options,
    query,
  }: {
    activeIndex: number;
    onActiveIndexChange: (index: number) => void;
    onSelect: (option: ComposerMentionOption) => void;
    options: ComposerMentionOption[];
    query: string;
  } = $props();
</script>

<div
  class="floating-menu-surface absolute bottom-full left-0 z-40 mb-2 max-h-72 w-full overflow-y-auto rounded-lg border border-zinc-700 bg-zinc-950 p-1.5 shadow-2xl"
  role="listbox"
  tabindex="-1"
  aria-label="Add context reference"
  onmousedown={(event) => event.preventDefault()}
>
  <div
    class="px-2 pb-1 pt-0.5 text-[10px] uppercase tracking-wide text-zinc-500"
  >
    Add context
  </div>

  {#each options as option, index (option.id)}<div>
      <button
        type="button"
        class={index === activeIndex
          ? "flex w-full items-center gap-2 rounded-md bg-sky-500/10 px-2 py-2 text-left text-xs text-sky-100"
          : "flex w-full items-center gap-2 rounded-md px-2 py-2 text-left text-xs text-zinc-300 hover:bg-zinc-800"}
        role="option"
        aria-selected={index === activeIndex}
        onmouseenter={() => onActiveIndexChange(index)}
        onclick={() => onSelect(option)}
      >
        <ComposerContextOptionIcon {option}></ComposerContextOptionIcon>

        <span class="min-w-0 flex-1">
          <span class="block truncate font-medium">{option.label}</span>

          <span class="mt-0.5 block truncate text-[10px] text-zinc-500">
            {option.detail}
          </span>
        </span>
      </button>
    </div>{/each}

  {#if options.length === 0}<div
      class="px-2 pb-2 pt-2 text-[11px] text-zinc-500"
    >
      {#if query}{"No matching categories"}{:else}{"No context categories available"}{/if}
    </div>{/if}
</div>
