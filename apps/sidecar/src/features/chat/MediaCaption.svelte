<script lang="ts">
  let { label, mediaType }: { label: string; mediaType?: string } = $props();
</script>

<div class="user-media-caption" title={label}>
  <span class="truncate">{label}</span>

  {#if mediaType}<span>{mediaType}</span>{/if}
</div>
