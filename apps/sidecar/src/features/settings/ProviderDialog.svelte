<script lang="ts">
  import type { SaveProviderRequest } from "../../api/contracts/settings";
  import type { ProviderSettings } from "../../api/contracts/settings";
  import type { ProviderTemplate } from "../../api/contracts/settings";
  import SettingsEditorDialog from "./SettingsEditorDialog.svelte";
  import { Code2 } from "@lucide/svelte";
  import ProviderForm from "./ProviderForm.svelte";

  let {
    onCancel,
    onDelete,
    onSave,
    provider,
    providerTemplates,
    saving,
  }: {
    onCancel: () => void;
    onDelete?: () => void;
    onSave: (request: SaveProviderRequest) => void;
    provider?: ProviderSettings;
    providerTemplates: ProviderTemplate[];
    saving: boolean;
  } = $props();

  let editing = $derived(Boolean(provider));
</script>

<SettingsEditorDialog
  ariaLabel={editing ? "Edit provider" : "Add provider"}
  {onCancel}
  {saving}
  subtitle={editing
    ? "Update the provider endpoint and credentials."
    : "Configure an API provider and optionally import its model templates."}
  title={editing ? "Edit provider" : "Add provider"}
  >{#snippet icon()}<Code2 size={16} aria-hidden="true"></Code2>{/snippet}
  <ProviderForm
    dialog
    {provider}
    {providerTemplates}
    {saving}
    {onCancel}
    {onDelete}
    {onSave}
  ></ProviderForm>
</SettingsEditorDialog>
