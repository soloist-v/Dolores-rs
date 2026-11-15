<script lang="ts">
  import { PackageOpen } from "@lucide/svelte";
  import SettingsEditorDialog from "../settings/SettingsEditorDialog.svelte";
  import InstallationManager from "./InstallationManager.svelte";
  let { onCancel }: { onCancel: () => void } = $props();
</script>

<SettingsEditorDialog
  ariaLabel="Environments and installers"
  title="Environments and installers"
  subtitle="Manage resources and installations on the connected host"
  saving={false}
  {onCancel}
>
  {#snippet icon()}<PackageOpen size={18} />{/snippet}
  <div class="min-h-0 overflow-y-auto p-4"><InstallationManager /></div>
</SettingsEditorDialog>
