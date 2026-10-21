<script lang="ts">
  import { dialogFocus } from "../../lib/dom";
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { WorkspaceOpenerSettings } from "../../api/contracts/settings";

  import { errorMessage } from "../../lib/format";
  import { open } from "../../platform/dialogs";
  import SettingsInput from "./SettingsInput.svelte";
  import type { WorkspaceOpenerKind } from "../../api/contracts/settings";
  import { File } from "@lucide/svelte";
  import WorkspaceCommandInput from "./WorkspaceCommandInput.svelte";
  import WorkspaceOpenerIconPicker from "./WorkspaceOpenerIconPicker.svelte";
  import { LoaderCircle } from "@lucide/svelte";
  import { RefreshCw } from "@lucide/svelte";
  import { Image } from "@lucide/svelte";
  import { watch } from "../../lib/reactivity.svelte";
  import { rememberWorkspaceIcon } from "../../lib/icons.svelte";
  import { desktopApi as api } from "../../platform/operations";
  import { isDesktop } from "../../platform/desktop";

  let {
    canDelete,
    deleteConfirm,
    editor,
    error,
    onCancel,
    onChange,
    onDelete,
    onSave,
  }: {
    canDelete: boolean;
    deleteConfirm: boolean;
    editor: { index: number | null; item: WorkspaceOpenerSettings };
    error: string;
    onCancel: () => void;
    onChange: (item: WorkspaceOpenerSettings) => void;
    onDelete: () => void;
    onSave: () => void;
  } = $props();

  let item = $derived(editor.item);

  let iconBusy = $state<"command" | "file" | null>(null);
  const setIconBusy = (update: StateUpdate<typeof iconBusy>) => {
    iconBusy = applyStateUpdate(iconBusy, update);
  };

  let iconError = $state("");
  const setIconError = (update: StateUpdate<typeof iconError>) => {
    iconError = applyStateUpdate(iconError, update);
  };

  async function acquireIcon(source: "command" | "file", value: string) {
    setIconBusy(source);
    setIconError("");
    try {
      const entry = await api.acquireWorkspaceOpenerIcon({
        request: { source, value },
      });
      rememberWorkspaceIcon(entry);
      onChange({ ...item, icon: entry.value });
    } catch (acquireError) {
      setIconError(errorMessage(acquireError));
    } finally {
      setIconBusy(null);
    }
  }

  async function chooseIconFile() {
    const selected = await open({
      directory: false,
      multiple: false,
      title: "Import workspace opener icon",
      filters: [
        {
          name: "Applications and icons",
          extensions: ["exe", "dll", "ico", "png", "jpg", "jpeg", "webp"],
        },
      ],
    });
    if (typeof selected === "string") {
      await acquireIcon("file", selected);
    }
  }

  watch(
    () => [onCancel],
    () => {
      function closeOnEscape(event: globalThis.KeyboardEvent) {
        if (event.key === "Escape") {
          onCancel();
        }
      }
      window.addEventListener("keydown", closeOnEscape);
      return () => window.removeEventListener("keydown", closeOnEscape);
    },
  );
</script>

<div
  class="workspace-opener-dialog-overlay startup-progress-overlay fixed inset-0 z-[60] grid place-items-center p-4"
  role="dialog"
  use:dialogFocus
  tabindex="-1"
  aria-modal="true"
  aria-labelledby="workspace-opener-editor-title"
  onmousedown={onCancel}
>
  <div
    role="presentation"
    class="workspace-opener-dialog startup-progress-dialog flex max-h-[84vh] w-full max-w-[360px] flex-col overflow-hidden border"
    onmousedown={(event) => event.stopPropagation()}
    onkeydown={(event) => {
      if (
        event.key === "Enter" &&
        !(event.target instanceof HTMLTextAreaElement)
      ) {
        event.preventDefault();
      }
    }}
  >
    <div class="workspace-opener-dialog-header px-4 pb-2 pt-4">
      <div class="min-w-0 flex-1">
        <div
          id="workspace-opener-editor-title"
          class="text-sm font-medium text-zinc-100"
        >
          {#if editor.index == null}{"Add workspace opener"}{:else}{"Edit workspace opener"}{/if}
        </div>

        <div class="mt-0.5 text-[11px] text-zinc-500">
          Changes are applied to Desktop settings when you save this opener.
        </div>
      </div>
    </div>

    <div
      class="workspace-opener-dialog-body min-h-0 flex-1 space-y-4 overflow-y-auto px-4 pb-4 pt-2"
    >
      <div class="workspace-opener-dialog-grid grid grid-cols-2 gap-2">
        <SettingsInput
          label="Display name"
          value={item.label}
          onChange={(label) => onChange({ ...item, label })}
        ></SettingsInput>

        <SettingsInput
          label="ID"
          value={item.id}
          onChange={(id) => onChange({ ...item, id })}
        ></SettingsInput>
      </div>

      <label class="block">
        <div class="text-[11px] uppercase tracking-wide text-zinc-500">
          Type
        </div>

        <select
          class="mt-1 h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
          value={item.kind}
          onchange={(event) =>
            onChange({
              ...item,
              kind: event.currentTarget.value as WorkspaceOpenerKind,
            })}
        >
          <option value="fileManager">File manager</option>

          <option value="command">Command</option>
        </select>
      </label>

      {#if item.kind === "command"}<WorkspaceCommandInput
          value={item.command}
          onChange={(command) => onChange({ ...item, command })}
        ></WorkspaceCommandInput>{/if}

      <div class="workspace-opener-icon-field">
        <div class="text-[11px] uppercase tracking-wide text-zinc-500">
          Icon
        </div>

        <WorkspaceOpenerIconPicker
          value={item.icon}
          onChange={(icon) => {
            setIconError("");
            onChange({ ...item, icon });
          }}
        ></WorkspaceOpenerIconPicker>

        {#if isDesktop}<div class="workspace-opener-icon-actions">
            {#if item.kind === "command"}<button
                type="button"
                disabled={!item.command.trim() || iconBusy != null}
                onclick={() => void acquireIcon("command", item.command)}
              >
                {#if iconBusy === "command"}<LoaderCircle
                    size={13}
                    class="animate-spin"
                    aria-hidden="true"
                  ></LoaderCircle>{:else}<RefreshCw size={13} aria-hidden="true"
                  ></RefreshCw>{/if}

                <span>Get from command</span>
              </button>{/if}

            <button
              type="button"
              disabled={iconBusy != null}
              onclick={() => void chooseIconFile()}
            >
              {#if iconBusy === "file"}<LoaderCircle
                  size={13}
                  class="animate-spin"
                  aria-hidden="true"
                ></LoaderCircle>{:else}<Image size={13} aria-hidden="true"
                ></Image>{/if}

              <span>Import icon</span>
            </button>
          </div>
        {/if}
        {#if iconError}<div class="workspace-opener-icon-error" role="status">
            {iconError}
          </div>{/if}
      </div>

      {#if item.kind === "command"}<label class="block">
          <div class="text-[11px] uppercase tracking-wide text-zinc-500">
            Arguments
          </div>

          <div class="workspace-opener-field-help">
            One per line. Use
            {"{workspace}"}
            for the workspace path.
          </div>

          <textarea
            class="mt-1 min-h-24 w-full resize-y rounded border border-zinc-800 bg-zinc-950 px-2 py-1.5 font-mono text-xs text-zinc-300 outline-none focus:border-sky-500"
            value={item.args.join("\n")}
            oninput={(event) =>
              onChange({
                ...item,
                args: event.currentTarget.value.split(/\r?\n/),
              })}></textarea>
        </label>{/if}

      {#if error}<div
          class="rounded bg-rose-500/10 px-3 py-2 text-xs text-rose-200"
        >
          {error}
        </div>{/if}
    </div>

    <div
      class="workspace-opener-dialog-footer flex items-center gap-2 border-t border-zinc-800 px-4 py-3"
    >
      {#if editor.index != null}<button
          type="button"
          class={deleteConfirm
            ? "rounded bg-rose-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-rose-400"
            : "rounded px-2 py-1.5 text-xs text-rose-300 hover:bg-rose-500/10 disabled:opacity-40"}
          disabled={!canDelete}
          onclick={onDelete}
        >
          {#if deleteConfirm}{"Confirm delete"}{:else}{"Delete"}{/if}
        </button>{/if}

      <div class="min-w-0 flex-1"></div>

      <button
        type="button"
        class="workspace-opener-cancel-button"
        onclick={onCancel}>Cancel</button
      >

      <button
        type="button"
        class="workspace-opener-save-button"
        onclick={onSave}
      >
        {#if editor.index == null}{"Add opener"}{:else}{"Apply changes"}{/if}
      </button>
    </div>
  </div>
</div>
