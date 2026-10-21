<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { RuleSettings } from "../../api/contracts/settings";
  import { Plus } from "@lucide/svelte";
  import RuleRow from "./RuleRow.svelte";

  let {
    rules,
    saveRule,
    deleteRule,
    saving,
  }: {
    rules: RuleSettings[];
    saveRule: (request: { id: number; rule: string }) => void;
    deleteRule: (id: number) => void;
    saving: boolean;
  } = $props();

  let draft = $state("");
  const setDraft = (update: StateUpdate<typeof draft>) => {
    draft = applyStateUpdate(draft, update);
  };

  function commit(rule: { id: number; rule: string }) {
    const trimmed = rule.rule.trim();
    if (!trimmed) {
      return;
    }
    saveRule({ id: rule.id, rule: trimmed });
  }
</script>

<div class="space-y-2">
  <form
    class="flex gap-2"
    onsubmit={(event) => {
      event.preventDefault();
      const trimmed = draft.trim();
      if (!trimmed) {
        return;
      }
      saveRule({ id: 0, rule: trimmed });
      setDraft("");
    }}
  >
    <input
      class="h-8 flex-1 rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
      placeholder="New rule (e.g. Reply in concise Chinese)"
      value={draft}
      oninput={(event) => setDraft(event.currentTarget.value)}
    />

    <button
      class="grid size-8 place-items-center rounded border border-zinc-700 bg-zinc-800 text-zinc-200 hover:bg-zinc-700 disabled:opacity-50"
      disabled={saving || draft.trim().length === 0}
      type="submit"
      title="Add agent rule"
      aria-label="Add agent rule"
    >
      <Plus size={14} aria-hidden="true"></Plus>
    </button>
  </form>

  {#if rules.length === 0}<div
      class="rounded border border-dashed border-zinc-800 px-3 py-3 text-center text-xs text-zinc-500"
    >
      No custom rules yet
    </div>{:else}<div class="space-y-1">
      {#each rules as rule (rule.id)}<RuleRow
          {rule}
          {saving}
          onSave={commit}
          onDelete={deleteRule}
        ></RuleRow>{/each}
    </div>{/if}

  <div class="text-[11px] leading-5 text-zinc-500">
    Custom rules are appended to the agent&apos;s built-in rule list at runtime.
  </div>
</div>
