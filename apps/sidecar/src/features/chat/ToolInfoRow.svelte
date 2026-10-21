<script lang="ts">
  let { label, value }: { label: string; value: string } = $props();
</script>

<div class="tool-info-row">
  <div>{label}</div>

  <div title={value}>{value || "-"}</div>
</div>
