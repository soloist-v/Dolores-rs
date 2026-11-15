<script lang="ts">
  import type { ChildSessionSummary } from "../../api/contracts/sessions";
  import type { AppTheme } from "../../app/theme";
  import ReadOnlyConversation from "../agents/ReadOnlyConversation.svelte";
  let {
    child,
    refreshKey,
    theme,
  }: { child: ChildSessionSummary; refreshKey: number; theme: AppTheme } =
    $props();
</script>

<ReadOnlyConversation sessionId={child.id} {refreshKey} {theme} />
