<script lang="ts">
  import SettingsEditorDialog from "./SettingsEditorDialog.svelte";
  import { Trash2 } from "@lucide/svelte";
  import SettingsDeleteConfirmation from "./SettingsDeleteConfirmation.svelte";

  let {
    description,
    label,
    onCancel,
    onConfirm,
    saving,
  }: {
    description: string;
    label: string;
    onCancel: () => void;
    onConfirm: () => void;
    saving: boolean;
  } = $props();
</script>

<SettingsEditorDialog
  ariaLabel={label}
  {onCancel}
  {saving}
  subtitle="This action cannot be undone."
  title={label}
  >{#snippet icon()}<Trash2 size={16} aria-hidden="true"></Trash2>{/snippet}
  <SettingsDeleteConfirmation
    {description}
    {label}
    {saving}
    {onCancel}
    {onConfirm}
  ></SettingsDeleteConfirmation>
</SettingsEditorDialog>
