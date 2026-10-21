<script lang="ts">
  import type { UsageMetrics } from "../../api/contracts/chat";
  import { usagePercent } from "../chat/utils";
  import { usageDetailRows } from "../chat/utils";
  import { styleString } from "../../lib/dom";
  import type { StyleProperties } from "../../lib/dom";

  let { usage }: { usage: UsageMetrics | null } = $props();

  let percent = $derived(usage ? usagePercent(usage!) : null);

  let tone = $derived(
    usage == null || percent == null
      ? "neutral"
      : percent >= 85
        ? "danger"
        : percent >= 60
          ? "warn"
          : "ok",
  );

  let label = $derived(
    usage == null
      ? "Usage unavailable"
      : percent == null
        ? "Token usage"
        : `${Math.round(percent)}% context used`,
  );

  let showDetails = $derived(usage != null);

  let detailsId = $derived(showDetails ? "context-usage-details" : undefined);
</script>

<div class="usage-indicator-shell">
  <!-- svelte-ignore a11y_no_noninteractive_tabindex (Focus makes the informational tooltip available to keyboard users.) -->
  <div
    class={`usage-indicator usage-indicator-${tone}`}
    title={!showDetails ? label : undefined}
    aria-describedby={detailsId}
    aria-label={label}
    role="img"
    tabindex={showDetails ? 0 : undefined}
    style={styleString({
      "--usage-percent": `${Math.min(Math.max(percent ?? 0, 0), 100)}%`,
    } as StyleProperties)}
  >
    <span></span>
  </div>

  {#if showDetails}<div id={detailsId} class="usage-details" role="tooltip">
      {#each usageDetailRows(usage!) as [rowLabel, value], index (rowLabel)}<div
          class={`usage-details-row${index === 0 ? " usage-details-row-primary" : ""}`}
        >
          <span
            >{rowLabel}
            :</span
          >

          <span>{value}</span>
        </div>{/each}
    </div>{/if}
</div>
