<script lang="ts">
  let {
    label,
    onChange,
    placeholder,
    value,
  }: {
    label: string;
    onChange: (value: string) => void;
    placeholder?: string;
    value: string;
  } = $props();
</script>

<label class="block">
  <div class="text-[11px] uppercase tracking-wide text-zinc-500">{label}</div>

  <textarea
    class="mt-1 min-h-20 w-full resize-y rounded border border-zinc-800 bg-zinc-950 px-2 py-1.5 font-mono text-xs leading-5 text-zinc-300 outline-none focus:border-sky-500"
    {placeholder}
    {value}
    oninput={(event) => onChange(event.currentTarget.value)}></textarea>
</label>
