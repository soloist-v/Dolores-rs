<script lang="ts">
  import type { SettingsOverview } from "../../api/contracts/settings";
  import type { SaveDesktopSettingsRequest } from "../../api/contracts/settings";
  import DesktopSettingsGroup from "./DesktopSettingsGroup.svelte";
  import SettingsPreferenceRow from "./SettingsPreferenceRow.svelte";
  import SettingsDirectoryInput from "./SettingsDirectoryInput.svelte";
  import SettingsInput from "./SettingsInput.svelte";
  import WorkspaceOpenersEditor from "./WorkspaceOpenersEditor.svelte";
  import { createAutoSavingSettings } from "../../lib/autosave.svelte";

  let {
    overview,
    saveDesktopSettings,
  }: {
    overview: SettingsOverview;
    saveDesktopSettings: (request: SaveDesktopSettingsRequest) => Promise<void>;
  } = $props();

  let savedSettings: SaveDesktopSettingsRequest = $derived({
    dataHome: overview.dataHome,
    globalStopHotkey: overview.globalStopHotkey,
    logDirectory: overview.logDirectory,
    sessionPageSize: overview.sessionPageSize,
    workspaceOpeners: overview.workspaceOpeners,
  });

  const draftEditor = createAutoSavingSettings(
    () => savedSettings,
    (value) => saveDesktopSettings(value),
    400,
  );
  let draft = $derived(draftEditor.value);
  const setDraft = draftEditor.set;

  function updateDraft(patch: Partial<SaveDesktopSettingsRequest>) {
    setDraft((current) => ({ ...current, ...patch }));
  }
</script>

<div class="desktop-settings-layout">
  <DesktopSettingsGroup title="Storage">
    <div class="settings-list">
      <SettingsPreferenceRow
        title="Data home"
        description="Location used for sessions, configuration, and local application data."
      >
        <SettingsDirectoryInput
          hideLabel
          label="Data home"
          resolvedPath={overview.dataHomeResolved}
          value={draft.dataHome}
          onChange={(dataHome) => updateDraft({ dataHome })}
        ></SettingsDirectoryInput>
      </SettingsPreferenceRow>

      <SettingsPreferenceRow
        title="Log directory"
        description="Directory where Sidecar and agent runtime logs are written."
      >
        <SettingsDirectoryInput
          hideLabel
          label="Log directory"
          resolvedPath={overview.logDirectoryResolved}
          value={draft.logDirectory}
          onChange={(logDirectory) => updateDraft({ logDirectory })}
        ></SettingsDirectoryInput>
      </SettingsPreferenceRow>
    </div>
  </DesktopSettingsGroup>

  <DesktopSettingsGroup title="Hotkeys">
    <div class="settings-list">
      <SettingsPreferenceRow
        title="Global stop hotkey"
        description="System-wide shortcut used to interrupt the active agent run."
      >
        <SettingsInput
          hideLabel
          label="Global stop hotkey"
          value={draft.globalStopHotkey}
          onChange={(globalStopHotkey) => updateDraft({ globalStopHotkey })}
        ></SettingsInput>
      </SettingsPreferenceRow>
    </div>
  </DesktopSettingsGroup>

  <DesktopSettingsGroup title="Page">
    <div class="settings-list">
      <SettingsPreferenceRow
        title="Sessions per project batch"
        description="Number of sessions loaded at a time inside each project on the home screen."
      >
        <select
          class="h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
          aria-label="Sessions per project batch"
          value={draft.sessionPageSize}
          onchange={(event) =>
            updateDraft({ sessionPageSize: Number(event.currentTarget.value) })}
        >
          <option value={10}>10</option>

          <option value={20}>20</option>

          <option value={50}>50</option>
        </select>
      </SettingsPreferenceRow>
    </div>
  </DesktopSettingsGroup>

  <DesktopSettingsGroup title="Regular">
    <WorkspaceOpenersEditor
      value={draft.workspaceOpeners}
      onChange={(workspaceOpeners) => updateDraft({ workspaceOpeners })}
    ></WorkspaceOpenersEditor>
  </DesktopSettingsGroup>
</div>
