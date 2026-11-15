<script lang="ts">
  import type { RuntimeKind } from "../../api/contracts/installations";
  import SettingsDirectoryInput from "../settings/SettingsDirectoryInput.svelte";
  let {
    busy,
    onSubmit,
    onCancel,
  }: {
    busy: boolean;
    onSubmit: (runtime: RuntimeKind, name: string, path: string) => void;
    onCancel: () => void;
  } = $props();
  let runtime = $state<RuntimeKind>("node");
  let name = $state("");
  let path = $state("");
</script>

<form
  class="space-y-3 rounded-lg border border-zinc-800 p-3 text-xs"
  onsubmit={(event) => {
    event.preventDefault();
    onSubmit(runtime, name.trim(), path.trim());
  }}
>
  <fieldset disabled={busy} class="space-y-3">
    <label class="block"
      >Runtime
      <select
        aria-label="Runtime"
        bind:value={runtime}
        class="mt-1 block w-full rounded border border-zinc-700 bg-zinc-950 p-2"
      >
        <option value="node">Node.js</option><option value="python"
          >Python</option
        ><option value="uv">uv</option><option value="powershell"
          >PowerShell</option
        ><option value="lua">Lua</option>
      </select>
    </label>
    <label class="block"
      >Environment name
      <input
        required
        bind:value={name}
        class="mt-1 block w-full rounded border border-zinc-700 bg-zinc-950 p-2"
        placeholder="Environment name"
      />
    </label>
    <SettingsDirectoryInput
      label="Existing environment directory on the host"
      value={path}
      resolvedPath=""
      onChange={(value) => (path = value)}
    />
    <p class="text-zinc-500">
      Commands are verified before registration. Select a default explicitly
      after adding an environment.
    </p>
    <div class="flex justify-end gap-2">
      <button
        type="button"
        class="rounded border border-zinc-700 px-3 py-2"
        onclick={onCancel}>Cancel</button
      >
      <button
        type="submit"
        disabled={!name.trim() || !path.trim()}
        class="rounded bg-sky-600 px-3 py-2 text-white disabled:opacity-50"
        >Add environment</button
      >
    </div>
  </fieldset>
</form>
