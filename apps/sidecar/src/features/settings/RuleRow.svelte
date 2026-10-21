<script lang="ts">
  import { focusElement } from "../../lib/dom";
  import { untrack } from "svelte";

  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { RuleSettings } from "../../api/contracts/settings";
  import { Save } from "@lucide/svelte";
  import { LoaderCircle } from "@lucide/svelte";
  import { X } from "@lucide/svelte";
  import { Trash2 } from "@lucide/svelte";
  import { watch } from "../../lib/reactivity.svelte";

  let {
    rule,
    saving,
    onSave,
    onDelete,
  }: {
    rule: RuleSettings;
    saving: boolean;
    onSave: (rule: { id: number; rule: string }) => void;
    onDelete: (id: number) => void;
  } = $props();

  let editing = $state(false);
  const setEditing = (update: StateUpdate<typeof editing>) => {
    editing = applyStateUpdate(editing, update);
  };

  let draft = $state(untrack(() => rule.rule));
  const setDraft = (update: StateUpdate<typeof draft>) => {
    draft = applyStateUpdate(draft, update);
  };

  watch(
    () => [rule.rule],
    () => {
      setDraft(rule.rule);
    },
  );
</script>

{#if editing}<form
    class="flex gap-2"
    onsubmit={(event) => {
      event.preventDefault();
      const trimmed = draft.trim();
      if (!trimmed) {
        return;
      }
      onSave({ id: rule.id, rule: trimmed });
      setEditing(false);
    }}
  >
    <input
      use:focusElement
      class="h-8 flex-1 rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
      value={draft}
      oninput={(event) => setDraft(event.currentTarget.value)}
    />

    <button
      class="grid size-8 place-items-center rounded border border-sky-500/40 bg-sky-500/10 text-sky-100 hover:bg-sky-500/20 disabled:opacity-50"
      disabled={saving || draft.trim().length === 0}
      type="submit"
      title={saving ? "Saving agent rule" : "Save agent rule"}
      aria-label={saving ? "Saving agent rule" : "Save agent rule"}
    >
      {#if saving}<LoaderCircle
          size={14}
          class="animate-spin"
          aria-hidden="true"
        ></LoaderCircle>{:else}<Save size={14} aria-hidden="true"></Save>{/if}
    </button>

    <button
      class="grid size-8 place-items-center rounded border border-zinc-800 bg-transparent text-zinc-400 hover:bg-zinc-800"
      onclick={() => {
        setDraft(rule.rule);
        setEditing(false);
      }}
      type="button"
      title="Cancel editing agent rule"
      aria-label="Cancel editing agent rule"
    >
      <X size={14} aria-hidden="true"></X>
    </button>
  </form>{:else}<div class="grid grid-cols-[minmax(0,1fr)_auto] gap-2">
    <button
      type="button"
      aria-label="Edit agent rule"
      class="flex h-8 cursor-text items-center rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300"
      onclick={() => setEditing(true)}
    >
      <span class="truncate" title={rule.rule}>
        {rule.rule}
      </span>
    </button>

    <button
      class="grid size-8 place-items-center rounded border border-zinc-800 bg-transparent text-zinc-400 hover:bg-zinc-800 disabled:opacity-50"
      disabled={saving}
      onclick={() => onDelete(rule.id)}
      type="button"
      title="Delete agent rule"
      aria-label="Delete agent rule"
    >
      <Trash2 size={14} aria-hidden="true"></Trash2>
    </button>
  </div>{/if}
