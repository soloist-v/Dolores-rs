<script lang="ts">
  import type { ModelSettings } from "../../api/contracts/settings";
  import type { SaveModelRequest } from "../../api/contracts/settings";
  import type { ProviderSettings } from "../../api/contracts/settings";
  import type { ProviderTemplate } from "../../api/contracts/settings";
  import SettingsEditorDialog from "./SettingsEditorDialog.svelte";
  import { Sparkles } from "@lucide/svelte";
  import ModelForm from "./ModelForm.svelte";

  let {
    defaultProviderId,
    model,
    onCancel,
    onSave,
    providers,
    providerTemplates,
    saving,
  }: {
    defaultProviderId?: string;
    model?: ModelSettings;
    onCancel: () => void;
    onSave: (request: SaveModelRequest) => void;
    providers: ProviderSettings[];
    providerTemplates: ProviderTemplate[];
    saving: boolean;
  } = $props();

  let editing = $derived(Boolean(model));
</script>

<SettingsEditorDialog
  ariaLabel={editing ? "Edit model" : "Add model"}
  {onCancel}
  {saving}
  subtitle={editing
    ? `Update ${model?.name || model?.apiModel || "this model"}.`
    : "Configure a model and assign it to a provider."}
  title={editing ? "Edit model" : "Add model"}
  >{#snippet icon()}<Sparkles size={16} aria-hidden="true"></Sparkles>{/snippet}
  <ModelForm
    dialog
    {defaultProviderId}
    {model}
    {providers}
    {providerTemplates}
    {saving}
    {onCancel}
    {onSave}
  ></ModelForm>
</SettingsEditorDialog>
