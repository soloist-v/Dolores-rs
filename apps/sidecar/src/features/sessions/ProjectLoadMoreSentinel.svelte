<script lang="ts">
  import { LoaderCircle } from "@lucide/svelte";
  import { watch } from "../../lib/reactivity.svelte";

  let {
    loading,
    onVisible,
  }: {
    loading: boolean;
    onVisible: () => void;
  } = $props();

  let sentinelRef: { current: HTMLDivElement | null } = { current: null };

  watch(
    () => [loading],
    () => {
      const node = sentinelRef.current;
      if (!node || loading) {
        return;
      }
      const observer = new IntersectionObserver(
        (entries) => {
          if (entries.some((entry) => entry.isIntersecting)) {
            onVisible();
          }
        },
        { rootMargin: "160px 0px" },
      );
      observer.observe(node);
      return () => observer.disconnect();
    },
  );
</script>

<div
  bind:this={sentinelRef.current}
  class="flex h-8 items-center justify-center text-zinc-600"
>
  {#if loading}<LoaderCircle
      size={12}
      class="animate-spin"
      aria-label="Loading more sessions"
    ></LoaderCircle>{/if}
</div>
