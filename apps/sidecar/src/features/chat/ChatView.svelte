<script lang="ts">
  import ConversationTimeline from "./ConversationTimeline.svelte";
  import type { ChatItem, ConversationRun } from "../../api/contracts/chat";
  import type { SessionSummary } from "../../api/contracts/sessions";
  import type { AgentRunError } from "../../api/contracts/events";
  import type { StreamPreview } from "../../app/streamPreviewState";
  import type { ContextRecoverySnapshot } from "../../app/contextRecoveryState";
  import type { AppTheme } from "../../app/theme";
  import { shouldShowContinue } from "../../app/continuationState";
  import FileChangeDiffDialog from "./FileChangeDiffDialog.svelte";
  import RunFileChangesCard from "./RunFileChangesCard.svelte";
  import { createFileChangesState } from "./fileChangesState.svelte";
  import AgentDirectoryPanel from "./AgentDirectoryPanel.svelte";
  let {
    autoFollowRequestKey,
    contextRecovery,
    firstItemIndex,
    runFailure,
    runIsRunning,
    run,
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
    run: ConversationRun | null;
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
  const currentSessionId = $derived(session.id);
  let expandedChanges = $state<Record<string, boolean>>({});
  let selectedChange = $state<{
    sessionId: string;
    runId: string;
    path: string;
  } | null>(null);
  $effect(() => {
    void currentSessionId;
    expandedChanges = {};
    selectedChange = null;
  });
  const visibleRunIds = $derived.by(() => {
    const result = new Set<string>();
    for (const item of timeline) {
      const runId = item.metadata?.run_id;
      if (typeof runId === "string" && runId) result.add(runId);
    }
    // File events can precede the first persisted message of the active run.
    if (run?.runId) result.add(run.runId);
    return [...result];
  });
  const visibleRunsKey = $derived(JSON.stringify(visibleRunIds));
  const fileChanges = createFileChangesState(
    () => currentSessionId,
    () => visibleRunsKey,
  );
  const recordedRuns = $derived(
    visibleRunIds.flatMap((id) =>
      fileChanges.runs[id] ? [fileChanges.runs[id]] : [],
    ),
  );
</script>

<section class="relative flex min-h-0 flex-1 flex-col overflow-hidden">
  <AgentDirectoryPanel sessionId={session.id} {theme} />
  <div class="relative flex min-h-0 flex-1 flex-col">
    <ConversationTimeline
      sessionId={session.id}
      {timeline}
      {theme}
      {loading}
      {loadingOlder}
      {hasOlder}
      {loadOlder}
      {olderError}
      {firstItemIndex}
      {streamPreview}
      {contextRecovery}
      {runFailure}
      {autoFollowRequestKey}
      {onRequestTruncate}
    />
    {#if shouldShowContinue({ run, runIsRunning })}
      <button
        type="button"
        class="timeline-continue-button"
        title="Continue conversation"
        aria-label="Continue conversation"
        onclick={onContinueFromTail}>Continue</button
      >
    {/if}
  </div>
  {#if recordedRuns.length || fileChanges.error}
    <section
      aria-label="Recorded file changes panel"
      class="max-h-[35%] shrink-0 overflow-y-auto border-t border-zinc-500/20 px-2"
    >
      {#if fileChanges.error}
        <button
          type="button"
          class="p-2 text-xs text-amber-600"
          title={fileChanges.error}
          onclick={() => fileChanges.refresh()}
          >Could not load recorded file changes. Retry</button
        >
      {/if}
      {#each recordedRuns as changes (changes.runId)}
        <RunFileChangesCard
          {changes}
          expanded={expandedChanges[changes.runId] ?? false}
          onToggle={(open) => {
            expandedChanges[changes.runId] = open;
          }}
          onSelect={(path) => {
            selectedChange = {
              sessionId: session.id,
              runId: changes.runId,
              path,
            };
          }}
        />
      {/each}
    </section>
  {/if}
</section>
{#if selectedChange && selectedChange.sessionId === session.id}
  {#key `${selectedChange.sessionId}:${selectedChange.runId}:${selectedChange.path}`}
    <FileChangeDiffDialog
      sessionId={selectedChange.sessionId}
      runId={selectedChange.runId}
      path={selectedChange.path}
      revision={fileChanges.runs[selectedChange.runId]}
      onClose={() => {
        selectedChange = null;
      }}
    />
  {/key}
{/if}
