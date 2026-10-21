<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { WorkspaceOpenersSettings } from "../../api/contracts/settings";
  import type { WorkspaceOpenerSettings } from "../../api/contracts/settings";
  import { Plus } from "@lucide/svelte";
  import WorkspaceOpenerIcon from "./WorkspaceOpenerIcon.svelte";
  import { workspaceOpenerSummary } from "./utils";
  import { Star } from "@lucide/svelte";
  import { Edit3 } from "@lucide/svelte";
  import WorkspaceOpenerEditorDialog from "./WorkspaceOpenerEditorDialog.svelte";

  let {
    onChange,
    value,
  }: {
    onChange: (value: WorkspaceOpenersSettings) => void;
    value: WorkspaceOpenersSettings;
  } = $props();

  let editor = $state<{
    index: number | null;
    item: WorkspaceOpenerSettings;
  } | null>(null);
  const setEditor = (update: StateUpdate<typeof editor>) => {
    editor = applyStateUpdate(editor, update);
  };

  let editorError = $state("");
  const setEditorError = (update: StateUpdate<typeof editorError>) => {
    editorError = applyStateUpdate(editorError, update);
  };

  let deleteConfirm = $state(false);
  const setDeleteConfirm = (update: StateUpdate<typeof deleteConfirm>) => {
    deleteConfirm = applyStateUpdate(deleteConfirm, update);
  };

  let enabledItems = $derived(value.items.filter((item) => item.enabled));

  function updateItem(index: number, patch: Partial<WorkspaceOpenerSettings>) {
    const previous = value.items[index];
    const items = value.items.map((item, itemIndex) =>
      itemIndex === index ? { ...item, ...patch } : item,
    );
    let defaultId = value.defaultId;
    if (patch.id != null && previous.id === defaultId) {
      defaultId = patch.id;
    }
    if (patch.enabled === false && previous.id === defaultId) {
      defaultId = items.find((item) => item.enabled)?.id ?? defaultId;
    }
    onChange({ defaultId, items });
  }

  function deleteItem(index: number) {
    const removed = value.items[index];
    const items = value.items.filter((_item, itemIndex) => itemIndex !== index);
    const defaultId =
      removed.id === value.defaultId
        ? (items.find((item) => item.enabled)?.id ?? items[0]?.id ?? "")
        : value.defaultId;
    onChange({ defaultId, items });
  }

  function openNewEditor() {
    const id = `custom-${Date.now().toString(36)}`;
    setEditor({
      index: null,
      item: {
        id,
        label: "New opener",
        kind: "command",
        command: "",
        args: ["{workspace}"],
        icon: "app",
        enabled: true,
      },
    });
    setEditorError("");
    setDeleteConfirm(false);
  }

  function openItemEditor(index: number) {
    const item = value.items[index];
    setEditor({ index, item: { ...item, args: [...item.args] } });
    setEditorError("");
    setDeleteConfirm(false);
  }

  function closeEditor() {
    setEditor(null);
    setEditorError("");
    setDeleteConfirm(false);
  }

  function applyEditor() {
    if (!editor) {
      return;
    }
    const item = {
      ...editor!.item,
      id: editor!.item.id.trim(),
      label: editor!.item.label.trim(),
      command: editor!.item.command.trim(),
    };
    if (!item.id) {
      setEditorError("Opener ID is required.");
      return;
    }
    if (!item.label) {
      setEditorError("Display name is required.");
      return;
    }
    if (item.kind === "command" && !item.command) {
      setEditorError("Command is required for a command opener.");
      return;
    }
    if (
      value.items.some(
        (existing, index) =>
          index !== editor!.index && existing.id.trim() === item.id,
      )
    ) {
      setEditorError(`Another opener already uses the ID “${item.id}”.`);
      return;
    }
    const previous = editor!.index == null ? null : value.items[editor!.index];
    const items =
      editor!.index == null
        ? [...value.items, item]
        : value.items.map((existing, index) =>
            index === editor!.index ? item : existing,
          );
    const firstEnabled = items.find((existing) => existing.enabled);
    if (!firstEnabled) {
      setEditorError("At least one workspace opener must remain enabled.");
      return;
    }
    let defaultId = value.defaultId;
    if (!defaultId) {
      defaultId = firstEnabled.id;
    } else if (previous?.id === defaultId) {
      defaultId = item.enabled ? item.id : firstEnabled.id;
    } else if (
      !items.some((existing) => existing.enabled && existing.id === defaultId)
    ) {
      defaultId = firstEnabled.id;
    }
    onChange({ defaultId, items });
    closeEditor();
  }
</script>

<div class="workspace-openers-editor">
  <div class="workspace-openers-header">
    <div class="min-w-0 flex-1">
      <div class="settings-preference-title">Workspace openers</div>

      <div class="settings-preference-description">
        Choose a default or edit how applications open the current workspace.
      </div>
    </div>

    <button
      type="button"
      class="workspace-opener-add-button"
      title="Add workspace opener"
      aria-label="Add workspace opener"
      onclick={openNewEditor}
    >
      <span>Add workspace opener</span>

      <Plus size={14} aria-hidden="true"></Plus>
    </button>
  </div>

  <div class="workspace-opener-list">
    {#each value.items as item, index (`${item.id}:${index}`)}<div
        class="workspace-opener-row group"
      >
        <span class="workspace-opener-icon">
          <WorkspaceOpenerIcon icon={item.icon} size={15}></WorkspaceOpenerIcon>
        </span>

        <button
          type="button"
          class="workspace-opener-name"
          title={`${item.label || item.id} - ${workspaceOpenerSummary(item)}`}
          onclick={() => openItemEditor(index)}
        >
          {item.label || item.id}
        </button>

        <button
          type="button"
          class={item.id === value.defaultId
            ? "workspace-opener-default is-default"
            : "workspace-opener-default"}
          title={item.id === value.defaultId
            ? "Default opener"
            : "Set as default opener"}
          aria-label={item.id === value.defaultId
            ? "Default opener"
            : "Set as default opener"}
          disabled={!item.enabled}
          onclick={() => onChange({ ...value, defaultId: item.id })}
        >
          <Star
            size={13}
            fill={item.id === value.defaultId ? "currentColor" : "none"}
            aria-hidden="true"
          ></Star>

          {#if item.id === value.defaultId}<span>Default</span>{/if}
        </button>

        <button
          type="button"
          role="switch"
          aria-checked={item.enabled}
          aria-label={`${item.enabled ? "Disable" : "Enable"} ${item.label}`}
          title={item.enabled ? "Enabled" : "Disabled"}
          disabled={item.enabled && enabledItems.length === 1}
          class={item.enabled
            ? "workspace-opener-switch is-enabled"
            : "workspace-opener-switch"}
          onclick={() => updateItem(index, { enabled: !item.enabled })}
        >
          <span></span>
        </button>

        <button
          type="button"
          class="workspace-opener-edit-button"
          title="Edit opener"
          aria-label={`Edit ${item.label}`}
          onclick={() => openItemEditor(index)}
        >
          <Edit3 size={13} aria-hidden="true"></Edit3>
        </button>
      </div>{/each}
  </div>

  {#if editor}<WorkspaceOpenerEditorDialog
      {editor}
      error={editorError}
      {deleteConfirm}
      canDelete={editor!.index != null &&
        value.items.length > 1 &&
        !(value.items[editor!.index]?.enabled && enabledItems.length === 1)}
      onCancel={closeEditor}
      onChange={(item) => {
        setEditor({ ...editor!, item });
        setEditorError("");
        setDeleteConfirm(false);
      }}
      onDelete={() => {
        if (editor!.index == null) {
          return;
        }
        if (!deleteConfirm) {
          setDeleteConfirm(true);
          return;
        }
        deleteItem(editor!.index);
        closeEditor();
      }}
      onSave={applyEditor}
    ></WorkspaceOpenerEditorDialog>{/if}
</div>
