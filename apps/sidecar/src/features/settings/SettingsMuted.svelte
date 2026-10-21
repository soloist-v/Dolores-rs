<script lang="ts">
  let { text }: { text: string } = $props();
</script>

<div
  class="rounded border border-dashed border-zinc-800 px-3 py-4 text-center text-xs text-zinc-500"
>
  {text}
</div>
