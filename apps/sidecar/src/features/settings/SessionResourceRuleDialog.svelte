<script lang="ts">
  import { untrack } from "svelte";

  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { SessionResourceItem } from "../../api/contracts/sessions";
  import type { SessionResourceKind } from "../../api/contracts/sessions";
  import type { SessionRuleEffect } from "../../api/contracts/sessions";
  import type { SessionResourceRule } from "../../api/contracts/sessions";
  import SettingsEditorDialog from "./SettingsEditorDialog.svelte";
  import { SlidersHorizontal } from "@lucide/svelte";
  import { Save } from "@lucide/svelte";

  let {
    error,
    items,
    kind,
    onCancel,
    onSave,
    rules,
    saving,
  }: {
    error: string | null;
    items: SessionResourceItem[];
    kind: SessionResourceKind;
    onCancel: () => void;
    onSave: (targetId: string, effect: SessionRuleEffect) => Promise<void>;
    rules: SessionResourceRule[];
    saving: boolean;
  } = $props();

  let includeAll = $derived(
    rules.some((rule) => rule.targetId === "*" && rule.effect === "include"),
  );

  let initialEffect: SessionRuleEffect = $derived(
    includeAll ? "exclude" : "include",
  );

  let effect = $state<SessionRuleEffect>(untrack(() => initialEffect));
  const setEffect = (update: StateUpdate<typeof effect>) => {
    effect = applyStateUpdate(effect, update);
  };

  let targetId = $state(
    untrack(() =>
      initialEffect === "exclude"
        ? (items[0]?.id ?? "")
        : (items[0]?.id ?? "*"),
    ),
  );
  const setTargetId = (update: StateUpdate<typeof targetId>) => {
    targetId = applyStateUpdate(targetId, update);
  };

  const wildcardLabel = "All MCP servers";

  const resourceLabel = "MCP server";

  function changeEffect(nextEffect: SessionRuleEffect) {
    setEffect(nextEffect);
    if (nextEffect === "exclude" && targetId === "*") {
      setTargetId(items[0]?.id ?? "");
    } else if (nextEffect === "include" && !targetId) {
      setTargetId("*");
    }
  }
</script>

<SettingsEditorDialog
  ariaLabel={`Add ${resourceLabel} rule`}
  {onCancel}
  {saving}
  subtitle="Add or replace one explicit include or exclude rule."
  title={`Add ${resourceLabel} rule`}
  >{#snippet icon()}<SlidersHorizontal size={16} aria-hidden="true"
    ></SlidersHorizontal>{/snippet}
  <form
    class="flex min-h-0 flex-1 flex-col"
    onsubmit={(event) => {
      event.preventDefault();
      if (targetId && !saving) void onSave(targetId, effect);
    }}
  >
    <div class="grid gap-3 px-4 py-4">
      <label class="block">
        <div class="text-[11px] uppercase tracking-wide text-zinc-500">
          Effect
        </div>

        <select
          class="session-resource-rule-select mt-1 h-8 w-full rounded border px-2 text-xs"
          value={effect}
          onchange={(event) =>
            changeEffect(event.currentTarget.value as SessionRuleEffect)}
        >
          <option value="include">Include</option>

          <option value="exclude">Exclude</option>
        </select>
      </label>

      <label class="block">
        <div class="text-[11px] uppercase tracking-wide text-zinc-500">
          Target
        </div>

        <select
          class="session-resource-rule-select mt-1 h-8 w-full rounded border px-2 text-xs"
          value={targetId}
          onchange={(event) => setTargetId(event.currentTarget.value)}
        >
          {#if effect === "include"}<option value="*">{wildcardLabel}</option
            >{/if}

          {#each items as item (item.id)}<option value={item.id}>
              {item.name}
              {#if item.globallyAvailable}{""}{:else}{" (globally unavailable)"}{/if}
            </option>{/each}
        </select>
      </label>

      {#if error}<div
          class="rounded border border-rose-500/35 bg-rose-500/10 px-3 py-2 text-xs leading-5 text-rose-200"
        >
          {error}
        </div>{/if}
    </div>

    <div
      class="mt-auto flex justify-end gap-2 border-t border-zinc-800 px-4 py-3"
    >
      <button
        type="button"
        disabled={saving}
        class="rounded px-3 py-1.5 text-xs text-zinc-400 hover:bg-zinc-800 disabled:opacity-50"
        onclick={onCancel}>Cancel</button
      >

      <button
        type="submit"
        disabled={!targetId || saving}
        class="rounded bg-sky-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-sky-400 disabled:opacity-50"
      >
        {#if saving}{"Saving..."}{:else}{"Save rule"}{/if}
      </button>
    </div>
  </form>
</SettingsEditorDialog>
