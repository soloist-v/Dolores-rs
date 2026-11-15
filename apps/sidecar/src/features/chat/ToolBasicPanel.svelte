<script lang="ts">
  import MessageFiles from "./MessageFiles.svelte";
  import type { ToolCall } from "../../api/contracts/chat";
  import type { AppTheme } from "../../app/theme";
  import ToolInfoRow from "./ToolInfoRow.svelte";
  import { formatDateTime } from "../../lib/format";
  import ToolJsonBlock from "./ToolJsonBlock.svelte";
  import ToolResultBlock from "./ToolResultBlock.svelte";

  let {
    toolCall,
    theme,
  }: {
    toolCall: ToolCall;
    theme: AppTheme;
  } = $props();
</script>

<div class="tool-basic-grid">
  <ToolInfoRow label="Tool" value={toolCall.toolName}></ToolInfoRow>

  <ToolInfoRow label="Status" value={toolCall.status}></ToolInfoRow>

  <ToolInfoRow label="Call ID" value={toolCall.toolCallId}></ToolInfoRow>

  <ToolInfoRow label="Run ID" value={toolCall.runId}></ToolInfoRow>

  <ToolInfoRow label="Started" value={formatDateTime(toolCall.startedAt)}
  ></ToolInfoRow>

  <ToolInfoRow
    label="Finished"
    value={toolCall.finishedAt ? formatDateTime(toolCall.finishedAt) : ""}
  ></ToolInfoRow>

  <ToolJsonBlock label="Arguments" value={toolCall.args} {theme}
  ></ToolJsonBlock>

  <ToolResultBlock value={toolCall.resultText ?? ""} {theme}></ToolResultBlock>

  <MessageFiles metadata={toolCall.metadata} />

  {#if toolCall.actualExecutions?.length}<ToolJsonBlock
      label="Execution record"
      value={toolCall.actualExecutions}
      {theme}
    ></ToolJsonBlock>{/if}

  <ToolJsonBlock label="Metadata" value={toolCall.metadata} {theme}
  ></ToolJsonBlock>
</div>
