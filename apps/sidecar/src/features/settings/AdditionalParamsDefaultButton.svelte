<script lang="ts">
  let {
    active,
    onClick,
  }: {
    active: boolean;
    onClick: () => void;
  } = $props();
</script>

<button
  type="button"
  class={`h-8 rounded px-2 text-xs transition-colors ${
    active
      ? "bg-sky-500 text-white"
      : "bg-zinc-900 text-zinc-400 hover:bg-zinc-800"
  }`}
  aria-pressed={active}
  onclick={onClick}>Default</button
>
