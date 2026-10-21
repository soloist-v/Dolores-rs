<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import { BUILTIN_WORKSPACE_ICONS } from "./utils";
  import WorkspaceOpenerIcon from "./WorkspaceOpenerIcon.svelte";
  import { ChevronDown } from "@lucide/svelte";
  import { Check } from "@lucide/svelte";
  import { watch } from "../../lib/reactivity.svelte";
  import { workspaceIconCatalog } from "../../lib/icons.svelte";

  let {
    onChange,
    value,
  }: {
    onChange: (value: string) => void;
    value: string;
  } = $props();

  let open = $state(false);
  const setOpen = (update: StateUpdate<typeof open>) => {
    open = applyStateUpdate(open, update);
  };

  let pickerRef: { current: HTMLDivElement | null } = { current: null };

  let customIcons = $derived(workspaceIconCatalog());

  let selected = $derived(
    BUILTIN_WORKSPACE_ICONS.find((entry) => entry.value === value) ??
      customIcons.find((entry) => entry.value === value),
  );

  watch(
    () => [open],
    () => {
      if (!open) {
        return;
      }
      function closeOnOutsidePointer(event: PointerEvent) {
        if (
          event.target instanceof Node &&
          !pickerRef.current?.contains(event.target as Node | null)
        ) {
          setOpen(false);
        }
      }
      window.addEventListener("pointerdown", closeOnOutsidePointer);
      return () =>
        window.removeEventListener("pointerdown", closeOnOutsidePointer);
    },
  );
</script>

<div bind:this={pickerRef.current} class="workspace-icon-picker">
  <button
    type="button"
    class="workspace-icon-picker-trigger"
    aria-haspopup="listbox"
    aria-expanded={open}
    onclick={() => setOpen((current) => !current)}
  >
    <span class="workspace-icon-picker-preview">
      <WorkspaceOpenerIcon icon={value} size={20}></WorkspaceOpenerIcon>
    </span>

    <span class="min-w-0 flex-1 truncate text-left">
      {selected?.label ?? "Application"}
    </span>

    <ChevronDown size={14} aria-hidden="true"></ChevronDown>
  </button>

  {#if open}<div
      class="workspace-icon-picker-options"
      role="listbox"
      tabindex="-1"
      aria-label="Icon"
    >
      {#each [...BUILTIN_WORKSPACE_ICONS, ...customIcons] as entry (entry.value)}<button
          type="button"
          role="option"
          aria-selected={entry.value === value}
          class={entry.value === value
            ? "workspace-icon-picker-option is-selected"
            : "workspace-icon-picker-option"}
          title={entry.label}
          onclick={() => {
            onChange(entry.value);
            setOpen(false);
          }}
        >
          <span class="workspace-icon-picker-option-preview">
            <WorkspaceOpenerIcon icon={entry.value} size={18}
            ></WorkspaceOpenerIcon>
          </span>

          <span class="truncate">{entry.label}</span>

          {#if entry.value === value}<Check size={13} aria-hidden="true"
            ></Check>{/if}
        </button>{/each}
    </div>{/if}
</div>
