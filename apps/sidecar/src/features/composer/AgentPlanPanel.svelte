<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { AgentPlan } from "../../app/agentPlanState";
  import { CheckCircle2 } from "@lucide/svelte";
  import { CircleAlert } from "@lucide/svelte";
  import { LoaderCircle } from "@lucide/svelte";
  import { Circle } from "@lucide/svelte";
  import { watch } from "../../lib/reactivity.svelte";

  let {
    plan,
    collapsed,
    terminalState,
    onToggle,
  }: {
    plan: AgentPlan;
    collapsed: boolean;
    terminalState: "completed" | "failed" | null;
    onToggle: () => void;
  } = $props();

  let panelRef: { current: HTMLElement | null } = { current: null };

  let hovered = $state(false);
  const setHovered = (update: StateUpdate<typeof hovered>) => {
    hovered = applyStateUpdate(hovered, update);
  };

  let focusWithin = $state(false);
  const setFocusWithin = (update: StateUpdate<typeof focusWithin>) => {
    focusWithin = applyStateUpdate(focusWithin, update);
  };

  let pinned = $derived(!collapsed);

  let expanded = $derived(pinned || hovered || focusWithin);

  let inProgressIndex = $derived(
    plan.items.findIndex((item) => item.status === "in_progress"),
  );

  let firstPendingIndex = $derived(
    plan.items.findIndex((item) => item.status === "pending"),
  );

  let allItemsCompleted = $derived(
    plan.items.every((item) => item.status === "completed"),
  );

  let currentIndex = $derived(
    inProgressIndex >= 0
      ? inProgressIndex
      : firstPendingIndex >= 0
        ? firstPendingIndex
        : Math.max(plan.items.length - 1, 0),
  );

  let runStatus = $derived(
    terminalState === "failed"
      ? "Failed"
      : terminalState === "completed"
        ? "Completed"
        : inProgressIndex >= 0 || allItemsCompleted
          ? "Running"
          : "Pending",
  );

  watch(
    () => [onToggle, pinned],
    () => {
      if (!pinned) {
        return;
      }
      const handlePointerDown = (event: PointerEvent) => {
        if (!panelRef.current?.contains(event.target as Node)) {
          onToggle();
        }
      };
      document.addEventListener("pointerdown", handlePointerDown, true);
      return () =>
        document.removeEventListener("pointerdown", handlePointerDown, true);
    },
  );
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions (Hover/focus reveal controls; all actions are buttons.) -->
<div
  role="region"
  bind:this={panelRef.current}
  class="sidecar-agent-plan relative z-30 mx-auto mb-2 flex w-fit justify-center"
  aria-label="Current plan"
  onmouseenter={() => setHovered(true)}
  onmouseleave={() => setHovered(false)}
  onfocuscapture={(event) => {
    if ((event.target as HTMLElement).matches(":focus-visible")) {
      setFocusWithin(true);
    }
  }}
  onblurcapture={(event) => {
    if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
      setFocusWithin(false);
    }
  }}
  onkeydown={(event) => {
    if (event.key === "Escape" && pinned) {
      event.stopPropagation();
      onToggle();
    }
  }}
>
  <button
    type="button"
    class={`agent-plan-toggle agent-plan-run-${runStatus.toLowerCase()}`}
    aria-expanded={expanded}
    aria-label={`Step ${currentIndex + 1} of ${plan.items.length}, ${runStatus}`}
    onclick={onToggle}
  >
    <span class="agent-plan-run-dot" aria-hidden="true"></span>

    <span
      >Step
      {currentIndex + 1}
      /
      {plan.items.length}</span
    >
  </button>

  {#if expanded}<div
      class="agent-plan-popover"
      role="region"
      aria-label="Task list"
    >
      <ol class="agent-plan-list">
        {#each plan.items as item, index (`${index}:${item.step}`)}<li
            class={`agent-plan-item agent-plan-item-${item.status} ${terminalState === "failed" && item.status === "in_progress" ? "agent-plan-item-failed" : ""}`}
          >
            <span class="agent-plan-status" aria-hidden="true">
              {#if item.status === "completed"}<CheckCircle2 size={14}
                ></CheckCircle2>{:else}{#if terminalState === "failed" && item.status === "in_progress"}<CircleAlert
                    size={14}

                  ></CircleAlert>{:else}{#if item.status === "in_progress"}<LoaderCircle
                      size={14}
                      class="animate-spin"
                    ></LoaderCircle>{:else}<Circle size={14}
                    ></Circle>{/if}{/if}{/if}
            </span>

            <span class="agent-plan-step">{item.step}</span>

            <span class="sr-only">
              {#if item.status === "completed"}{"Completed"}{:else}{#if terminalState === "failed" && item.status === "in_progress"}{"Failed"}{:else}{#if item.status === "in_progress"}{"Running"}{:else}{"Pending"}{/if}{/if}{/if}
            </span>
          </li>{/each}
      </ol>
    </div>{/if}
</div>
