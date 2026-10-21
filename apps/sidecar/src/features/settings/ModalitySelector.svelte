<script lang="ts">
  import SettingsCheckbox from "./SettingsCheckbox.svelte";

  let {
    label,
    onChange,
    value,
  }: {
    label: string;
    onChange: (value: string[]) => void;
    value: string[];
  } = $props();
</script>

<div>
  <div class="mb-1 text-[11px] uppercase tracking-wide text-zinc-500">
    {label}
  </div>

  <div class="grid grid-cols-2 gap-1">
    {#each ["text", "image", "audio", "video"] as modality (modality)}{@const checked =
        value.includes(modality)}
      <div
        class="flex h-8 items-center gap-2 rounded border border-zinc-800 px-2 text-xs text-zinc-300"
      >
        <SettingsCheckbox
          {checked}
          label={modality}
          onChange={(nextChecked) => {
            if (nextChecked) {
              onChange([...value, modality]);
            } else {
              onChange(value.filter((item) => item !== modality));
            }
          }}
        ></SettingsCheckbox>
      </div>{/each}
  </div>
</div>
