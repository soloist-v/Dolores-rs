<script lang="ts">
  let { label, value }: { label: string; value: string } = $props();
</script>

<div class="settings-field">
  <div class="text-[11px] uppercase tracking-wide text-zinc-500">{label}</div>

  <div class="mt-1 break-words text-xs leading-5 text-zinc-300" title={value}>
    {value || "Not set"}
  </div>
</div>
