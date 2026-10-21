<script lang="ts">
  let { text }: { text: string } = $props();
</script>

<div
  class="rounded border border-dashed border-zinc-800 px-3 py-8 text-center text-sm text-zinc-500"
>
  {text}
</div>
