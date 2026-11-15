<script lang="ts">
  import MessageFiles from "./MessageFiles.svelte";
  import { collaborationSource } from "./inputOrigin";
  import type { ChatItem } from "../../api/contracts/chat";
  import type { AppTheme } from "../../app/theme";
  import RunFailureCard from "./RunFailureCard.svelte";
  import ContextRecoveryMessage from "./ContextRecoveryMessage.svelte";
  import ToolItemCard from "./ToolItemCard.svelte";
  import { isRecoveryItem } from "./utils";
  import RecoveryUserCard from "./RecoveryUserCard.svelte";
  import UserMessageContent from "./UserMessageContent.svelte";
  import { readableText } from "../composer/document/model";
  import type { UserDocument } from "../../api/contracts/inputDocument";
  import CopyMessageButton from "./CopyMessageButton.svelte";
  import { RefreshCw } from "@lucide/svelte";
  import AssistantThinkingDetails from "./AssistantThinkingDetails.svelte";
  import CitationSources from "./CitationSources.svelte";
  import MarkdownContent from "./MarkdownContent.svelte";

  let {
    item,
    theme,
    onRequestTruncate,
  }: {
    item: ChatItem;
    theme: AppTheme;
    onRequestTruncate?: (item: ChatItem) => void;
  } = $props();

  let label = $derived(item.role || item.kind);

  let isTool = $derived(item.kind === "tool");

  let isStreaming = $derived(item.metadata?.streaming === true);
  let source = $derived(collaborationSource(item.metadata));
  const copyContent = $derived(
    item.role === "user" && item.metadata?.input_document
      ? readableText(item.metadata.input_document as UserDocument)
      : item.content,
  );
</script>

{#if item.kind === "run_failure"}<RunFailureCard message={item.content}
  ></RunFailureCard>{:else}{#if item.metadata?.contextRecovery === true}<ContextRecoveryMessage
      {item}
    ></ContextRecoveryMessage>{:else}{#if isTool}<ToolItemCard {item} {theme}
      ></ToolItemCard>{:else}<article
        class={source
          ? "timeline-message timeline-message-neutral"
          : item.role === "user"
            ? "timeline-message-user-row"
            : item.role === "assistant"
              ? "timeline-message timeline-message-assistant"
              : "timeline-message timeline-message-neutral"}
      >
        {#if source}
          <div class="rounded border border-zinc-500/20 p-2 text-xs">
            <div class="mb-1 break-all text-[11px] opacity-60">{source}</div>
            <UserMessageContent {item} />
            <CopyMessageButton content={copyContent} />
          </div>
        {:else if item.role === "user"}{#if isRecoveryItem(item)}<RecoveryUserCard
              {item}
            ></RecoveryUserCard>{:else}<div class="timeline-user-bubble-row">
              <div class="timeline-user-bubble-group">
                <div class="timeline-user-bubble">
                  <UserMessageContent {item}></UserMessageContent>
                  {#if item.metadata?.runtime_input_status === "accepted"}
                    <div class="mt-1 text-xs opacity-60" role="status">
                      Queued for the current task
                    </div>
                  {:else if item.metadata?.runtime_input_status === "not_applied"}
                    <div class="mt-1 text-xs opacity-60" role="status">
                      Task ended before this message was applied
                    </div>
                  {/if}
                </div>

                <div
                  class="timeline-user-bubble-actions"
                  aria-label="Message actions"
                >
                  <CopyMessageButton content={copyContent}></CopyMessageButton>

                  {#if onRequestTruncate}<button
                      type="button"
                      class="timeline-user-bubble-action timeline-user-bubble-action-reset"
                      title="Reset conversation from this message"
                      aria-label="Reset conversation from this message"
                      onclick={(event) => {
                        event.preventDefault();
                        event.stopPropagation();
                        onRequestTruncate(item);
                      }}
                    >
                      <RefreshCw size={12} aria-hidden="true"></RefreshCw>
                    </button>{/if}
                </div>
              </div>
            </div>{/if}{:else}{#if item.role !== "assistant"}<div
              class="timeline-meta mb-1 flex items-center gap-2 text-[11px]"
            >
              <span class="uppercase tracking-wide">{label}</span>

              {#if item.status}<span>{item.status}</span>{/if}
            </div>{/if}{/if}

        {#if item.role === "assistant" && item.reasoning && item.reasoning.trim().length > 0}<AssistantThinkingDetails
            reasoning={item.reasoning}
            open={isStreaming ? !item.content.trim() : undefined}
          ></AssistantThinkingDetails>{/if}

        {#if item.role === "assistant"}<MessageFiles
            metadata={item.metadata}
          />{/if}

        {#if item.role === "assistant" && item.content && item.content.trim().length > 0}<div
          >
            <MarkdownContent value={item.content}></MarkdownContent>
            <CitationSources metadata={item.metadata} />

            <div
              class="timeline-assistant-actions"
              aria-label="Message actions"
            >
              <CopyMessageButton content={copyContent}></CopyMessageButton>
            </div>
          </div>{:else}{#if item.role !== "assistant" && item.role !== "user"}<pre
              class="timeline-pre max-h-64 overflow-auto whitespace-pre-wrap break-words text-xs leading-5">
{item.content ||
                (item.reasoning && item.reasoning.trim().length > 0
                  ? "[thinking only]"
                  : "")}
</pre>{/if}{/if}
      </article>{/if}{/if}{/if}
