<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { ChatItem } from "../../api/contracts/chat";
  import type { AppTheme } from "../../app/theme";
  import type { ToolCall } from "../../api/contracts/chat";
  import { selectToolIcon } from "../../app/toolPresentation";
  import { toolStatusIndicator } from "../../app/toolPresentation";
  import { errorMessage } from "../../lib/format";
  import { toolEmojiFromMetadata } from "../../app/toolEmoji";
  import { toolSummaryLabel } from "./utils";
  import { CircleHelp } from "@lucide/svelte";
  import { ChevronRight } from "@lucide/svelte";
  import JsonTree from "./JsonTree.svelte";
  import ToolInspectorDialog from "./ToolInspectorDialog.svelte";
  import { api } from "../../api/operations";

  let { item, theme }: { item: ChatItem; theme: AppTheme } = $props();

  let loaded = $state(false);
  const setLoaded = (update: StateUpdate<typeof loaded>) => {
    loaded = applyStateUpdate(loaded, update);
  };

  let loading = $state(false);
  const setLoading = (update: StateUpdate<typeof loading>) => {
    loading = applyStateUpdate(loading, update);
  };

  let toolCall = $state<ToolCall | null>(null);
  const setToolCall = (update: StateUpdate<typeof toolCall>) => {
    toolCall = applyStateUpdate(toolCall, update);
  };

  let error = $state<string | null>(null);
  const setError = (update: StateUpdate<typeof error>) => {
    error = applyStateUpdate(error, update);
  };

  let inspectorOpen = $state(false);
  const setInspectorOpen = (update: StateUpdate<typeof inspectorOpen>) => {
    inspectorOpen = applyStateUpdate(inspectorOpen, update);
  };

  let failedIconSrc = $state<string | null>(null);
  const setFailedIconSrc = (update: StateUpdate<typeof failedIconSrc>) => {
    failedIconSrc = applyStateUpdate(failedIconSrc, update);
  };

  let icon = $derived(
    selectToolIcon(
      item.toolIcons ?? [],
      theme === "light" || theme === "light-glass" ? "light" : "dark",
    ),
  );

  let iconSrc = $derived(icon?.src.trim() || null);

  let statusIndicator = $derived(
    item.status ? toolStatusIndicator(item.status) : null,
  );

  async function loadDetails(force = false): Promise<ToolCall | null> {
    if (toolCall && !force) {
      return toolCall;
    }
    if ((loaded || loading) && !force) {
      return toolCall;
    }
    if (item.toolCallDbId == null) {
      setLoaded(true);
      setError("Tool detail id is missing.");
      return null;
    }
    setLoading(true);
    setError(null);
    try {
      const record = await api.loadToolCall({
        sessionId: item.sessionId,
        toolCallDbId: item.toolCallDbId,
        toolCallId: item.toolCallId ?? null,
      });
      setToolCall(record);
      if (!record) {
        setError("Tool detail was not found.");
      }
      return record;
    } catch (caught) {
      setError(errorMessage(caught));
      return null;
    } finally {
      setLoaded(true);
      setLoading(false);
    }
  }

  let tone = $derived(
    item.status === "error"
      ? "timeline-foldout-error"
      : "timeline-foldout-success",
  );
</script>

<details
  class={`timeline-foldout ${tone}`}
  ontoggle={(event) => {
    if (event.currentTarget.open) {
      void loadDetails();
    }
  }}
>
  <summary class="timeline-foldout-summary">
    {#if iconSrc && failedIconSrc !== iconSrc}<img
        class="size-4 shrink-0 object-contain"
        src={iconSrc}
        alt=""
        aria-hidden="true"
        loading="lazy"
        referrerPolicy="no-referrer"
        onerror={() => setFailedIconSrc(iconSrc)}
      />{:else}<span
        class="inline-flex size-4 shrink-0 items-center justify-center"
        aria-hidden="true"
      >
        {toolEmojiFromMetadata(item.metadata, item.toolCallId)}
      </span>{/if}

    <span class="min-w-0 truncate">{toolSummaryLabel(item.content)}</span>

    {#if statusIndicator}<span
        class="timeline-status timeline-status-symbol tool-status-indicator"
        role="img"
        title={statusIndicator.label}
        aria-label={statusIndicator.label}
      >
        {statusIndicator.symbol}
      </span>{/if}

    <button
      type="button"
      class="tool-inspector-button"
      title="Tool details"
      aria-label="Tool details"
      onclick={(event) => {
        event.preventDefault();
        event.stopPropagation();
        setInspectorOpen(true);
        void loadDetails();
      }}
    >
      <CircleHelp size={13} strokeWidth={2} aria-hidden="true"></CircleHelp>
    </button>

    <ChevronRight
      class="timeline-foldout-chevron"
      size={14}
      strokeWidth={2.1}
      aria-hidden="true"
    ></ChevronRight>
  </summary>

  <div class="timeline-detail-panel">
    <div class="timeline-meta mb-1 text-[11px] uppercase tracking-wide">
      Arguments
    </div>

    {#if loading}<pre
        class="timeline-pre max-h-64 overflow-auto whitespace-pre-wrap break-words text-xs leading-5">Loading arguments...</pre>{:else}{#if error}<pre
          class="timeline-pre max-h-64 overflow-auto whitespace-pre-wrap break-words text-xs leading-5">
{error}
</pre>{:else}{#if toolCall}<div class="json-tree-scroll max-h-80 overflow-auto">
            <JsonTree value={toolCall.args}></JsonTree>
          </div>{:else}<pre
            class="timeline-pre max-h-64 overflow-auto whitespace-pre-wrap break-words text-xs leading-5">
{"{}"}
</pre>{/if}{/if}{/if}
  </div>
</details>

{#if inspectorOpen}<ToolInspectorDialog
    {error}
    {item}
    {loading}
    onClose={() => setInspectorOpen(false)}
    onRefresh={() => {
      void loadDetails(true);
    }}
    {toolCall}
    {theme}
  ></ToolInspectorDialog>{/if}
