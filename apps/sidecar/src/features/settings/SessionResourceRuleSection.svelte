<script lang="ts">
  import type { SessionResourceItem } from "../../api/contracts/sessions";
  import type { SessionResourceKind } from "../../api/contracts/sessions";
  import type { SessionResourceRule } from "../../api/contracts/sessions";
  import { Plus } from "@lucide/svelte";
  import { LoaderCircle } from "@lucide/svelte";
  import IconButton from "../shared/IconButton.svelte";
  import { Trash2 } from "@lucide/svelte";

  let {
    items,
    kind,
    label,
    onAdd,
    onDelete,
    rules,
    savingKey,
  }: {
    items: SessionResourceItem[];
    kind: SessionResourceKind;
    label: string;
    onAdd: () => void;
    onDelete: (targetId: string) => void;
    rules: SessionResourceRule[];
    savingKey: string | null;
  } = $props();

  const wildcardLabel = "All MCP servers";

  const resourceById = $derived(new Map(items.map((item) => [item.id, item])));
</script>

<section class="session-resource-panel overflow-hidden rounded-lg border">
  <div
    class="session-resource-header flex items-center gap-3 border-b px-3 py-2.5"
  >
    <div class="min-w-0 flex-1">
      <div class="text-xs font-medium text-zinc-200">{label}</div>

      <div class="mt-0.5 text-[10px] text-zinc-500">
        Rules are evaluated in order-independent form; exclude takes priority.
      </div>
    </div>

    <button
      type="button"
      disabled={savingKey != null}
      class="session-resource-add-button flex shrink-0 items-center gap-1.5 rounded px-2 py-1.5 text-[11px] disabled:opacity-50"
      onclick={onAdd}
    >
      <Plus size={12} aria-hidden="true"></Plus>
      Add rule</button
    >
  </div>

  <div class="p-1.5">
    {#if rules.length === 0}<div
        class="px-2 py-5 text-center text-[11px] leading-5 text-zinc-500"
      >
        No rules. This session will not load any MCP servers.
      </div>{:else}{#each rules as rule (rule.targetId)}{@const item =
          resourceById.get(rule.targetId)}
        {@const name =
          rule.targetId === "*" ? wildcardLabel : (item?.name ?? rule.targetId)}
        {@const details =
          rule.targetId === "*"
            ? "Matches every globally available resource"
            : item
              ? item.globallyAvailable
                ? item.details || item.id
                : "Resource is unavailable in global settings"
              : "Resource no longer exists in global settings"}
        <div
          class="session-resource-item flex items-center gap-3 rounded-md px-2 py-2"
        >
          <span
            class={`session-resource-rule-effect session-resource-rule-effect-${rule.effect} shrink-0 rounded px-1.5 py-0.5 text-[10px] font-medium uppercase tracking-wide`}
          >
            {rule.effect}
          </span>

          <div class="min-w-0 flex-1">
            <div class="truncate text-xs text-zinc-200" title={name}>
              {name}
            </div>

            <div
              class="mt-0.5 truncate text-[10px] text-zinc-500"
              title={`${rule.targetId} · ${details}`}
            >
              {rule.targetId}
              ·
              {details}
            </div>
          </div>

          {#if savingKey === `${kind}:${rule.targetId}`}<LoaderCircle
              size={13}
              class="shrink-0 animate-spin text-sky-400"
              aria-hidden="true"
            ></LoaderCircle>{:else}<IconButton
              disabled={savingKey != null}
              label={`Delete ${rule.effect} rule for ${name}`}
              onClick={() => onDelete(rule.targetId)}
            >
              <Trash2 size={13} aria-hidden="true"></Trash2>
            </IconButton>{/if}
        </div>{/each}{/if}
  </div>
</section>
