<script lang="ts">
  import { tick } from "svelte";
  import SvelteVirtualChat from "@humanspeak/svelte-virtual-chat";
  import { ArrowDown } from "@lucide/svelte";
  import type { ChatItem } from "../../api/contracts/chat";
  import type { SessionSummary } from "../../api/contracts/sessions";
  import type { AgentRunError } from "../../api/contracts/events";
  import type { StreamPreview } from "../../app/streamPreviewState";
  import type { ContextRecoverySnapshot } from "../../app/contextRecoveryState";
  import type { AppTheme } from "../../app/theme";
  import { timelineItemKey } from "../../app/timelineItemKey";
  import { shouldShowContinue } from "../../app/continuationState";
  import { watch } from "../../lib/reactivity.svelte";
  import { projectTimeline } from "./timelineProjection";
  import TimelineHistoryHeader from "./TimelineHistoryHeader.svelte";
  import ChatItemCard from "./ChatItemCard.svelte";
  import EmptyState from "../shared/EmptyState.svelte";
  let {
    autoFollowRequestKey,
    contextRecovery,
    firstItemIndex,
    runFailure,
    runIsRunning,
    hasOlder,
    loading,
    loadingOlder,
    loadOlder,
    olderError,
    session,
    streamPreview,
    theme,
    timeline,
    onRequestTruncate,
    onContinueFromTail,
  }: {
    autoFollowRequestKey: number;
    contextRecovery: ContextRecoverySnapshot | null;
    firstItemIndex: number;
    runFailure: AgentRunError | null;
    runIsRunning: boolean;
    hasOlder: boolean;
    loading: boolean;
    loadingOlder: boolean;
    loadOlder: () => Promise<ChatItem[]>;
    olderError: string | null;
    session: SessionSummary;
    streamPreview: StreamPreview | null;
    theme: AppTheme;
    timeline: ChatItem[];
    onRequestTruncate: (item: ChatItem) => void;
    onContinueFromTail: () => void;
  } = $props();
  let chat = $state<{
    scrollToBottom: (options?: { smooth?: boolean }) => void;
    scrollToMessage: (id: string) => void;
  }>();
  let container: HTMLElement;
  let following = $state(true);
  let atTop = $state(false);
  let requestingHistory = false;
  const displayedTimeline = $derived(
    projectTimeline(
      timeline,
      session.id,
      streamPreview,
      contextRecovery,
      runFailure,
    ),
  );
  async function loadHistory() {
    if (
      requestingHistory ||
      loading ||
      loadingOlder ||
      !hasOlder ||
      timeline.length === 0
    )
      return;
    requestingHistory = true;
    const requestedSessionId = session.id;
    const requestOlder = loadOlder;
    try {
      // Let the virtual window render the scrolled-to messages before a fast
      // history response changes its shape, so prepend can capture that anchor.
      await tick();
      if (!container?.isConnected || session.id !== requestedSessionId) return;
      const viewport =
        container.querySelector<HTMLElement>(".timeline-viewport");
      // Mount reports scrollTop=0 before the initial bottom positioning. Do
      // not mistake that frame for the user requesting older history.
      if (
        !viewport ||
        (following && viewport.scrollHeight > viewport.clientHeight + 80)
      )
        return;
      const preservePosition =
        viewport &&
        viewport.scrollTop < viewport.scrollHeight - viewport.clientHeight - 80;
      const top = viewport?.getBoundingClientRect().top ?? 0;
      const anchor = Array.from(
        container.querySelectorAll<HTMLElement>("[data-sidecar-message-key]"),
      ).find((node) => node.getBoundingClientRect().bottom > top);
      const anchorId = anchor?.dataset.sidecarMessageKey;
      const anchorOffset = anchor
        ? anchor.getBoundingClientRect().top - top
        : 0;
      const rows = await requestOlder();
      await tick();
      if (!container?.isConnected || session.id !== requestedSessionId) return;
      if (rows.length && anchorId && viewport && preservePosition) {
        // The library can miss its prepend anchor when the virtual window and
        // history update in the same frame. Restore via its public scroll API.
        chat?.scrollToMessage(anchorId);
        const restoredScrollTop = viewport.scrollTop;
        // scrollToMessage writes scrollTop; the native scroll event updates
        // the virtual range on the next frame, before offsets can be measured.
        await new Promise<void>((resolve) =>
          requestAnimationFrame(() => resolve()),
        );
        await tick();
        if (!container?.isConnected || session.id !== requestedSessionId)
          return;
        // A newer user scroll takes precedence over this delayed correction.
        if (Math.abs(viewport.scrollTop - restoredScrollTop) > 1) return;
        const restored = Array.from(
          container.querySelectorAll<HTMLElement>("[data-sidecar-message-key]"),
        ).find((node) => node.dataset.sidecarMessageKey === anchorId);
        if (restored)
          viewport.scrollTop +=
            restored.getBoundingClientRect().top -
            viewport.getBoundingClientRect().top -
            anchorOffset;
      }
    } finally {
      requestingHistory = false;
    }
  }
  watch(
    () => [session.id, autoFollowRequestKey],
    () => {
      following = true;
      let cancelled = false;
      void tick().then(() => {
        if (!cancelled) chat?.scrollToBottom();
      });
      return () => {
        cancelled = true;
      };
    },
  );
  watch(
    () => [atTop, firstItemIndex, hasOlder, loading, loadingOlder, olderError],
    () => {
      if (atTop && !olderError) void loadHistory();
    },
  );
  function followLatest() {
    chat?.scrollToBottom({ smooth: true });
  }
</script>

<section
  bind:this={container}
  class="relative flex min-h-0 flex-1 flex-col overflow-hidden"
>
  {#if loading && !contextRecovery}<EmptyState text="Loading conversation..." />
  {:else if displayedTimeline.length}
    {#key session.id}
      <SvelteVirtualChat
        bind:this={chat}
        messages={displayedTimeline}
        getMessageId={(item) => String(timelineItemKey(item))}
        followBottomThresholdPx={80}
        containerClass="timeline-virtual-chat h-full"
        viewportClass="timeline-viewport h-full"
        onNeedHistory={loadHistory}
        onFollowBottomChange={(value) => {
          following = value;
        }}
        onDebugInfo={(info) => {
          atTop = info.scrollTop <= 48;
        }}
      >
        {#snippet header()}<TimelineHistoryHeader
            context={{
              hasOlder,
              loadingOlder,
              olderError,
              onRetry: () => void loadHistory(),
            }}
          />{/snippet}
        {#snippet renderMessage(item)}
          <div
            data-sidecar-message-key={String(timelineItemKey(item))}
            style="padding:0 8px 8px"
          >
            <ChatItemCard {item} {theme} {onRequestTruncate} />
          </div>
        {/snippet}
      </SvelteVirtualChat>
    {/key}
  {:else}<EmptyState text="No conversation records" />{/if}
  {#if displayedTimeline.length}
    <button
      type="button"
      class={`timeline-follow-button ${following ? "timeline-follow-button-active" : ""}`}
      title={following ? "Auto-follow enabled" : "Enable auto-follow"}
      aria-label={following ? "Auto-follow enabled" : "Enable auto-follow"}
      aria-pressed={following}
      onclick={followLatest}><ArrowDown size={15} strokeWidth={2.2} /></button
    >
  {/if}
  {#if shouldShowContinue( { timeline, hasRunFailure: runFailure != null, runIsRunning } )}<button
      type="button"
      class="timeline-continue-button"
      title="Continue conversation"
      aria-label="Continue conversation"
      onclick={onContinueFromTail}>Continue</button
    >{/if}
</section>
