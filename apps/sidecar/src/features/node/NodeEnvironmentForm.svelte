<script lang="ts">
  import { untrack } from "svelte";
  import type { NodeEnvironment } from "../../api/contracts/node";
  import SettingsDirectoryInput from "../settings/SettingsDirectoryInput.svelte";

  let {
    environment,
    defaultInstallDirectory,
    busy,
    onSubmit,
  }: {
    environment?: NodeEnvironment;
    defaultInstallDirectory: string;
    busy: boolean;
    onSubmit: (draft: {
      id?: string;
      name: string;
      mode: "existing" | "install";
      path: string;
    }) => void;
  } = $props();
  const initial = untrack(() => ({ environment, defaultInstallDirectory }));
  let mode = $state<"existing" | "install">("existing");
  let name = $state(initial.environment?.name ?? "");
  let existingPath = $state(initial.environment?.path ?? "");
  let installPath = $state(initial.defaultInstallDirectory);
  let path = $derived(mode === "existing" ? existingPath : installPath);
</script>

<form
  onsubmit={(event) => {
    event.preventDefault();
    if (!busy && name.trim() && path.trim()) {
      onSubmit({
        id: environment?.id,
        name: name.trim(),
        mode,
        path: path.trim(),
      });
    }
  }}
>
  <fieldset disabled={busy} class="space-y-4 px-4 py-4 text-xs">
    {#if !environment}
      <div class="grid grid-cols-2 gap-2" aria-label="Environment source">
        <button
          type="button"
          aria-pressed={mode === "existing"}
          class={`rounded border px-3 py-2 ${mode === "existing" ? "border-sky-500 text-sky-400" : "border-zinc-800 text-zinc-500"}`}
          onclick={() => (mode = "existing")}>Use existing environment</button
        >
        <button
          type="button"
          aria-pressed={mode === "install"}
          class={`rounded border px-3 py-2 ${mode === "install" ? "border-sky-500 text-sky-400" : "border-zinc-800 text-zinc-500"}`}
          onclick={() => (mode = "install")}>Install new environment</button
        >
      </div>
    {/if}
    <label class="block">
      <span class="text-[11px] uppercase tracking-wide text-zinc-500"
        >Environment name</span
      >
      <input
        required
        bind:value={name}
        class="mt-1 h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
        placeholder="e.g. Node.js for MCP"
      />
    </label>
    <SettingsDirectoryInput
      label={mode === "existing"
        ? "Environment directory"
        : "Installation directory"}
      value={path}
      resolvedPath={environment?.resolvedPath ?? ""}
      onChange={(value) => {
        if (mode === "existing") existingPath = value;
        else installPath = value;
      }}
    />
    <p class="text-[11px] leading-5 text-zinc-500">
      {#if mode === "existing"}
        Choose an existing Node.js installation folder or its bin directory. It
        must include node, npm and npx.
      {:else}
        The built-in installer downloads the latest Node.js from nodejs.org into
        this directory.
      {/if}
      Paths inside the Dolores executable directory are stored relative to it.
    </p>
    <p class="text-[11px] leading-5 text-zinc-500">
      After adding an environment, select it as default from the list.
    </p>
  </fieldset>
  <div class="flex justify-end border-t border-zinc-800 px-4 py-3">
    <button
      type="submit"
      disabled={busy || !name.trim() || !path.trim()}
      class="rounded bg-sky-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-sky-400 disabled:opacity-50"
    >
      {busy
        ? "Working..."
        : mode === "install"
          ? "Install environment"
          : environment
            ? "Save environment"
            : "Add environment"}
    </button>
  </div>
</form>
