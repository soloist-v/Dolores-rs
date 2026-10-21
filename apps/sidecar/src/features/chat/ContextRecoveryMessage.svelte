<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { ChatItem } from "../../api/contracts/chat";
  import { contextRecoveryEventsFromMetadata } from "./utils";
  import { LoaderCircle } from "@lucide/svelte";
  import { formatContextRecoveryElapsed } from "./utils";
  import { Check } from "@lucide/svelte";
  import { onMount } from "svelte";

  let { item }: { item: ChatItem } = $props();

  let startedAt = $derived(
    typeof item.metadata?.startedAt === "number"
      ? item.metadata.startedAt
      : Date.now(),
  );

  let events = $derived(contextRecoveryEventsFromMetadata(item.metadata));

  let now = $state((() => Date.now())());
  const setNow = (update: StateUpdate<typeof now>) => {
    now = applyStateUpdate(now, update);
  };

  onMount(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  });
</script>

<article class="timeline-message context-recovery-message" aria-live="polite">
  <div class="context-recovery-card">
    <div class="context-recovery-header">
      <LoaderCircle size={15} class="animate-spin" aria-hidden="true"
      ></LoaderCircle>

      <span class="context-recovery-title">Recovering conversation context</span
      >

      <span class="context-recovery-elapsed">
        {formatContextRecoveryElapsed(now - startedAt)}
      </span>
    </div>

    <ol
      class="context-recovery-timeline"
      aria-label="Context recovery progress"
    >
      {#each events as event, index (event.sequence)}{@const running =
          index === events.length - 1}
        <li
          class={`context-recovery-step ${running ? "context-recovery-step-running" : ""}`}
        >
          <span class="context-recovery-step-icon" aria-hidden="true">
            {#if running}<LoaderCircle size={13} class="animate-spin"
              ></LoaderCircle>{:else}<Check size={13}></Check>{/if}
          </span>

          <span>{event.message}</span>
        </li>{/each}
    </ol>
  </div>
</article>
