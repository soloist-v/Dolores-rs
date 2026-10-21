<script lang="ts">
  import { CircleAlert } from "@lucide/svelte";
  import { CheckCircle2 } from "@lucide/svelte";
  import { LoaderCircle } from "@lucide/svelte";
  import { Circle } from "@lucide/svelte";

  let {
    active,
    complete,
    error = false,
    label,
  }: {
    active: boolean;
    complete: boolean;
    error?: boolean;
    label: string;
  } = $props();

  let tone = $derived(
    error
      ? "startup-progress-step-error"
      : complete
        ? "startup-progress-step-complete"
        : active
          ? "startup-progress-step-active"
          : "startup-progress-step-pending",
  );
</script>

{#snippet marker()}{#if error}<CircleAlert size={14} aria-hidden="true"
    ></CircleAlert>{:else}{#if complete}<CheckCircle2
        size={14}
        aria-hidden="true"
      ></CheckCircle2>{:else}{#if active}<LoaderCircle
          size={14}
          class="animate-spin"
          aria-hidden="true"
        ></LoaderCircle>{:else}<Circle size={14} aria-hidden="true"
        ></Circle>{/if}{/if}{/if}{/snippet}
<div class={`startup-progress-step ${tone} flex items-center gap-2`}>
  <span class="grid size-5 shrink-0 place-items-center"
    >{@render marker?.()}</span
  >

  <span>{label}</span>
</div>
