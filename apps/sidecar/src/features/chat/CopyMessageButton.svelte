<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import { copyTextToClipboard } from "../../platform/browser";
  import { Copy } from "@lucide/svelte";
  import { Check } from "@lucide/svelte";
  import { CircleAlert } from "@lucide/svelte";
  import type { MouseEventFor } from "../../lib/dom";
  import { onMount } from "svelte";

  let { content }: { content: string } = $props();

  let status = $state<"idle" | "copied" | "failed">("idle");
  const setStatus = (update: StateUpdate<typeof status>) => {
    status = applyStateUpdate(status, update);
  };

  let resetTimerRef: { current: number | null } = { current: null };

  onMount(() => {
    return () => {
      if (resetTimerRef.current != null) {
        window.clearTimeout(resetTimerRef.current);
      }
    };
  });

  async function copyMessage(event: MouseEventFor<HTMLButtonElement>) {
    event.preventDefault();
    event.stopPropagation();
    const copied = await copyTextToClipboard(content);
    setStatus(copied ? "copied" : "failed");
    if (resetTimerRef.current != null) {
      window.clearTimeout(resetTimerRef.current);
    }
    resetTimerRef.current = window.setTimeout(() => {
      setStatus("idle");
      resetTimerRef.current = null;
    }, 1800);
  }

  let feedback = $derived(
    status === "copied"
      ? "Copied"
      : status === "failed"
        ? "Copy failed"
        : "Copy",
  );
</script>

<button
  type="button"
  class={status === "copied"
    ? "timeline-user-bubble-action timeline-user-bubble-action-copy-success"
    : status === "failed"
      ? "timeline-user-bubble-action timeline-user-bubble-action-copy-failed"
      : "timeline-user-bubble-action"}
  title={feedback}
  aria-label={feedback}
  disabled={!content.trim()}
  onclick={(event) => void copyMessage(event)}
>
  {#if status === "copied"}<Check size={12} aria-hidden="true"
    ></Check>{:else}{#if status === "failed"}<CircleAlert
        size={12}
        aria-hidden="true"
      ></CircleAlert>{:else}<Copy size={12} aria-hidden="true"></Copy>{/if}{/if}

  <span class="sr-only" aria-live="polite">
    {feedback}
  </span>
</button>
