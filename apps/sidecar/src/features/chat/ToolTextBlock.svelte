<script lang="ts">
  let { label, value }: { label: string; value: string } = $props();
</script>

<div class="tool-info-block">
  <div class="tool-info-label">{label}</div>

  <pre
    class="timeline-pre max-h-72 overflow-auto whitespace-pre-wrap break-words text-xs leading-5">
{value.trim() || "-"}
</pre>
</div>
