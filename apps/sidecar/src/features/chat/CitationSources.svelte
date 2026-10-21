<script lang="ts">
  let { metadata }: { metadata: Record<string, unknown> | null | undefined } =
    $props();
  const sources = $derived.by(() => {
    const raw = metadata?.citations;
    if (!Array.isArray(raw)) return [];
    const seen = new Set<string>();
    return raw.flatMap((value: unknown) => {
      if (
        !value ||
        typeof value !== "object" ||
        !("url" in value) ||
        typeof value.url !== "string"
      )
        return [];
      try {
        const url = new URL(value.url);
        if (!["https:", "http:"].includes(url.protocol) || seen.has(url.href))
          return [];
        seen.add(url.href);
        const title =
          "title" in value && typeof value.title === "string"
            ? value.title
            : url.hostname;
        return [{ url: url.href, title }];
      } catch {
        return [];
      }
    });
  });
</script>

{#if sources.length}<div
    class="mt-2 flex flex-wrap gap-2 text-xs"
    aria-label="Sources"
  >
    {#each sources as source (source.url)}<a
        class="rounded border border-zinc-500/25 px-2 py-1 text-blue-500 hover:underline"
        href={source.url}
        target="_blank"
        rel="noopener noreferrer">{source.title}</a
      >{/each}
  </div>{/if}
