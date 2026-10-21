<script lang="ts">
  let {
    hideLabel = false,
    label,
    onChange,
    placeholder,
    type = "text",
    value,
  }: {
    hideLabel?: boolean;
    label: string;
    onChange: (value: string) => void;
    placeholder?: string;
    type?: string;
    value: string;
  } = $props();
</script>

<label class="block">
  <div
    class={hideLabel
      ? "sr-only"
      : "text-[11px] uppercase tracking-wide text-zinc-500"}
  >
    {label}
  </div>

  <input
    class={`${hideLabel ? "" : "mt-1 "}h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500`}
    {placeholder}
    {type}
    {value}
    oninput={(event) => onChange(event.currentTarget.value)}
  />
</label>
