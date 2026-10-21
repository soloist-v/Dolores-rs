<script lang="ts">
  import type { SettingsTab } from "../../api/contracts/settings";
  import { SETTINGS_TABS } from "./utils";
  import type { Snippet } from "svelte";

  let {
    active,
    children,
    tab,
  }: {
    active: boolean;
    children: Snippet;
    tab: SettingsTab;
  } = $props();
</script>

<div
  id={`settings-panel-${tab}`}
  role="tabpanel"
  aria-label={SETTINGS_TABS.find((item) => item.id === tab)?.label}
  hidden={!active}
>
  {@render children?.()}
</div>
