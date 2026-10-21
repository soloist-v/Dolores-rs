<script lang="ts">
  import { Check, Pencil, Trash2 } from "@lucide/svelte";
  import type { NodeEnvironment } from "../../api/contracts/node";
  import IconButton from "../shared/IconButton.svelte";

  let {
    environment,
    isDefault,
    busy,
    onDefault,
    onEdit,
    onRemove,
  }: {
    environment: NodeEnvironment;
    isDefault: boolean;
    busy: boolean;
    onDefault: () => void;
    onEdit: () => void;
    onRemove: () => void;
  } = $props();
</script>

<article
  class="rounded-lg border border-zinc-800 px-3 py-3"
  aria-label={environment.name}
>
  <div class="flex items-start gap-2">
    <div class="min-w-0 flex-1">
      <div class="flex flex-wrap items-center gap-2">
        <span class="break-words font-medium text-zinc-200"
          >{environment.name}</span
        >
        {#if isDefault}
          <span
            class="inline-flex items-center gap-1 rounded bg-sky-500/10 px-1.5 py-0.5 text-[10px] text-sky-400"
          >
            <Check size={10} aria-hidden="true" /> Default
          </span>
        {/if}
      </div>
      <div class="mt-1 text-[11px] text-zinc-500">
        Node.js {environment.version} · npx {environment.npxVersion}
        · {environment.source === "installed"
          ? "Installed by Dolores"
          : "Existing installation"}
      </div>
    </div>
    <IconButton
      label={`Edit ${environment.name}`}
      disabled={busy}
      onClick={onEdit}
    >
      <Pencil size={13} aria-hidden="true" />
    </IconButton>
    <IconButton
      label={`Remove ${environment.name}`}
      disabled={busy}
      onClick={onRemove}
    >
      <Trash2 size={13} aria-hidden="true" />
    </IconButton>
  </div>
  <div
    class="mt-2 break-all font-mono text-[10px] text-zinc-400"
    title={environment.resolvedPath}
  >
    {environment.path}
  </div>
  {#if environment.error}
    <div class="mt-2 break-words text-[11px] text-rose-400">
      {environment.error}
    </div>
  {/if}
  {#if !isDefault}
    <button
      type="button"
      disabled={busy || !environment.available}
      aria-label={`Set ${environment.name} as default`}
      class="mt-2 rounded border border-zinc-700 px-2 py-1 text-[11px] text-zinc-300 hover:bg-zinc-800 disabled:opacity-50"
      onclick={onDefault}>Set default</button
    >
  {/if}
</article>
