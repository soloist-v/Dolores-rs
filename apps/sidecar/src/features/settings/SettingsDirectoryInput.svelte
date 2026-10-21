<script lang="ts">
  import { open } from "../../platform/dialogs";
  import { FolderOpen } from "@lucide/svelte";
  import { api } from "../../api/operations";

  let {
    hideLabel = false,
    label,
    onChange,
    resolvedPath,
    value,
  }: {
    hideLabel?: boolean;
    label: string;
    onChange: (value: string) => void;
    resolvedPath: string;
    value: string;
  } = $props();

  async function browseDirectory() {
    const selected = await open({
      defaultPath: resolvedPath || undefined,
      directory: true,
      multiple: false,
    });
    if (typeof selected !== "string") {
      return;
    }
    const normalized = await api.normalizeConfigPath({
      request: { path: selected },
    });
    onChange(normalized);
  }
</script>

<label class="block">
  <div
    class={hideLabel
      ? "sr-only"
      : "text-[11px] uppercase tracking-wide text-zinc-500"}
  >
    {label}
  </div>

  <div
    class={`${hideLabel ? "" : "mt-1 "}grid grid-cols-[minmax(0,1fr)_auto] gap-2`}
  >
    <input
      class="h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
      title={resolvedPath || value}
      {value}
      oninput={(event) => onChange(event.currentTarget.value)}
    />

    <button
      type="button"
      class="grid size-8 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800"
      title={`Browse ${label}`}
      aria-label={`Browse ${label}`}
      onclick={() => void browseDirectory()}
    >
      <FolderOpen size={14} aria-hidden="true"></FolderOpen>
    </button>
  </div>
</label>
